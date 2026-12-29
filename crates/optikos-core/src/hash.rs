//! Deterministic 64-bit structural hashing and label normalization for [`UiNode`] trees.
//!
//! Uses `XXH3_64` with explicit field-delimiter tags and semantic landmark ancestor
//! chains to assign stable cross-snapshot identities (`stable_hash`), enforcing per-snapshot
//! uniqueness via deterministic collision salting.

use std::collections::{HashMap, HashSet};

use xxhash_rust::xxh3::Xxh3;

use crate::node::UiNode;
use crate::role::Role;

/// Domain-separation tag preceding the normalized process name in `XXH3_64` hash input.
const TAG_PROCESS: u8 = 0x01;
/// Domain-separation tag preceding each semantic landmark ancestor entry.
const TAG_ANCESTOR: u8 = 0x02;
/// Domain-separation tag preceding the node's semantic [`Role`] discriminant.
const TAG_ROLE: u8 = 0x03;
/// Domain-separation tag preceding the normalized platform `automation_id`, when present.
const TAG_AUTOMATION_ID: u8 = 0x04;
/// Domain-separation tag preceding the normalized non-volatile accessible `name`.
const TAG_STATIC_NAME: u8 = 0x05;
/// Domain-separation tag preceding the sibling signature occurrence ordinal.
const TAG_SIBLING_ORDINAL: u8 = 0x06;
/// Domain-separation tag used when salting a colliding base hash to guarantee uniqueness.
const TAG_COLLISION_SALT: u8 = 0xFF;

/// Normalizes an accessible label or process name for deterministic hashing by trimming
/// outer whitespace and collapsing internal ASCII whitespace runs into single spaces.
///
/// Preallocates an output buffer sized to `input.len()` so normalization executes in a
/// single pass. Non-ASCII characters are preserved verbatim; only ASCII whitespace
/// triggers collapsing.
///
/// # Inputs
/// - `input`: Raw label or process name slice to normalize.
///
/// # Returns
/// - A new `String` with leading/trailing whitespace removed and internal ASCII
///   whitespace runs collapsed to a single `' '`.
#[must_use]
pub fn normalize_label(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_whitespace = false;

    for ch in input.trim().chars() {
        if ch.is_ascii_whitespace() {
            if !in_whitespace {
                out.push(' ');
                in_whitespace = true;
            }
        } else {
            out.push(ch);
            in_whitespace = false;
        }
    }

    out
}

/// Assigns deterministic 64-bit `stable_hash` values across an entire post-pruning window
/// subtree, enforcing per-snapshot uniqueness via deterministic collision salting.
///
/// Normalizes and lowercases `process_name` once, initializes an empty semantic landmark
/// stack and pre-order index path, and delegates recursive traversal to
/// [`assign_sibling_hashes`].
///
/// # Inputs
/// - `roots`: Mutable slice of root [`UiNode`] entries to hash in place.
/// - `process_name`: Owning OS process name scoped into every node's hash input.
/// - `used_hashes`: Mutable [`HashSet`] tracking hashes already claimed in the current
///   snapshot to prevent duplicate `stable_hash` assignments.
pub fn assign_tree_hashes(
    roots: &mut [UiNode],
    process_name: &str,
    used_hashes: &mut HashSet<u64>,
) {
    let norm_process = normalize_label(process_name).to_ascii_lowercase();
    let mut landmarks: Vec<(Role, String)> = Vec::new();
    let mut pre_order_path: Vec<usize> = Vec::new();

    assign_sibling_hashes(
        roots,
        &norm_process,
        &mut landmarks,
        &mut pre_order_path,
        used_hashes,
    );
}

/// Recursively assigns unique 64-bit `stable_hash` values to a slice of sibling
/// [`UiNode`] entries and their descendants.
///
/// For each sibling in tree order:
/// 1. Appends the sibling index to `pre_order_path`.
/// 2. Extracts normalized `automation_id` and non-volatile `static_name` (omitting `name`
///    when `node.role.has_volatile_name()` is `true` so dynamic text changes do not
///    destabilize identity).
/// 3. Computes a zero-based `ordinal` distinguishing identical
///    `(Role, automation_id, static_name)` signatures under the same parent.
/// 4. Hashes the canonical tuple via `compute_node_hash` and resolves any collisions
///    against `used_hashes` via `resolve_collision`.
/// 5. Pushes `(node.role, landmark_name)` onto `landmarks` before recursing only when
///    `node.role.is_semantic_landmark()` is `true`, skipping anonymous wrapper containers
///    so flattening preserves descendant hashes.
///
/// # Inputs
/// - `nodes`: Mutable slice of sibling [`UiNode`] entries to hash.
/// - `norm_process`: Pre-normalized, lowercase owning process name.
/// - `landmarks`: Active stack of semantic ancestor `(Role, normalized_name)` pairs.
/// - `pre_order_path`: Current tree path of sibling indices used for deterministic
///   collision salting.
/// - `used_hashes`: Set of 64-bit hashes already assigned within the current snapshot.
fn assign_sibling_hashes(
    nodes: &mut [UiNode],
    norm_process: &str,
    landmarks: &mut Vec<(Role, String)>,
    pre_order_path: &mut Vec<usize>,
    used_hashes: &mut HashSet<u64>,
) {
    // Tracks occurrence counts for identical `(Role, automation_id, static_name)` signatures
    // among siblings under the same semantic parent (SPEC §5.2.A.6).
    let mut signature_counts: HashMap<(Role, Option<String>, Option<String>), u32> =
        HashMap::with_capacity(nodes.len());

    for (idx, node) in nodes.iter_mut().enumerate() {
        pre_order_path.push(idx);

        let automation_id = node
            .automation_id()
            .map(normalize_label)
            .filter(|s| !s.is_empty());

        let static_name = if node.role.has_volatile_name() {
            None
        } else {
            node.name
                .as_deref()
                .map(normalize_label)
                .filter(|s| !s.is_empty())
        };

        let sig_key = (node.role, automation_id.clone(), static_name.clone());
        let ordinal = *signature_counts
            .entry(sig_key)
            .and_modify(|c| *c = c.saturating_add(1))
            .or_insert(0);

        let base_hash = compute_node_hash(
            norm_process,
            landmarks,
            node.role,
            automation_id.as_deref(),
            static_name.as_deref(),
            ordinal,
        );

        let unique_hash = resolve_collision(base_hash, pre_order_path, used_hashes);
        node.stable_hash = unique_hash;

        // Push semantic landmark onto ancestor chain before descending (anonymous wrappers
        // like Pane/Group are skipped so wrapper flattening preserves descendant hashes).
        let pushed_landmark = if node.role.is_semantic_landmark() {
            let landmark_name = static_name.unwrap_or_default();
            landmarks.push((node.role, landmark_name));
            true
        } else {
            false
        };

        assign_sibling_hashes(
            &mut node.children,
            norm_process,
            landmarks,
            pre_order_path,
            used_hashes,
        );

        if pushed_landmark {
            landmarks.pop();
        }
        pre_order_path.pop();
    }
}

/// Computes a deterministic 64-bit `XXH3_64` structural hash for a single node from its
/// canonical identity tuple.
///
/// Feeds each component sequentially into an [`Xxh3`] hasher preceded by explicit
/// single-byte domain-separation tags (`TAG_*`) and length prefixes via [`hash_str`] to
/// prevent concatenation collisions:
/// 1. `TAG_PROCESS`: Normalized lowercase owning process name.
/// 2. `TAG_ANCESTOR`: Count of semantic landmarks followed by each `(role, name)` pair.
/// 3. `TAG_ROLE`: Canonical role string from `role.as_str()`.
/// 4. `TAG_AUTOMATION_ID`: Presence byte (`1`/`0`) and optional developer `automation_id`.
/// 5. `TAG_STATIC_NAME`: Presence byte (`1`/`0`) and optional non-volatile label.
/// 6. `TAG_SIBLING_ORDINAL`: Little-endian `u32` disambiguating identical sibling
///    signatures under the same parent.
///
/// # Inputs
/// - `norm_process`: Pre-normalized, lowercase owning OS process name.
/// - `landmarks`: Active stack of semantic ancestor `(Role, normalized_name)` pairs.
/// - `role`: Canonical [`Role`] of the node.
/// - `automation_id`: Optional normalized platform automation identifier.
/// - `static_name`: Optional normalized non-volatile accessible name (`None` for roles
///   whose names change dynamically).
/// - `ordinal`: Zero-based occurrence count among siblings sharing the same
///   `(role, automation_id, static_name)` signature.
///
/// # Returns
/// - The raw 64-bit `XXH3_64` digest before collision salting.
fn compute_node_hash(
    norm_process: &str,
    landmarks: &[(Role, String)],
    role: Role,
    automation_id: Option<&str>,
    static_name: Option<&str>,
    ordinal: u32,
) -> u64 {
    let mut hasher = Xxh3::new();

    // 1. Application scope
    hasher.update(&[TAG_PROCESS]);
    hash_str(&mut hasher, norm_process);

    // 2. Semantic ancestor chain
    hasher.update(&[TAG_ANCESTOR]);
    hasher.update(&(landmarks.len() as u32).to_le_bytes());
    for (anc_role, anc_name) in landmarks {
        hash_str(&mut hasher, anc_role.as_str());
        hash_str(&mut hasher, anc_name);
    }

    // 3. Canonical node role
    hasher.update(&[TAG_ROLE]);
    hash_str(&mut hasher, role.as_str());

    // 4. Developer automation ID
    hasher.update(&[TAG_AUTOMATION_ID]);
    if let Some(id) = automation_id {
        hasher.update(&[1]);
        hash_str(&mut hasher, id);
    } else {
        hasher.update(&[0]);
    }

    // 5. Normalized static label
    hasher.update(&[TAG_STATIC_NAME]);
    if let Some(name) = static_name {
        hasher.update(&[1]);
        hash_str(&mut hasher, name);
    } else {
        hasher.update(&[0]);
    }

    // 6. Same-signature sibling disambiguator
    hasher.update(&[TAG_SIBLING_ORDINAL]);
    hasher.update(&ordinal.to_le_bytes());

    hasher.digest()
}

/// Guarantees per-snapshot uniqueness for a candidate `base_hash` by deterministic
/// collision salting.
///
/// Attempts to insert `base_hash` directly into `used_hashes`. When it is already
/// claimed, iteratively hashes `TAG_COLLISION_SALT`, `base_hash`, the length-prefixed
/// `pre_order_path` indices, and an incrementing `u32` counter until an unused 64-bit
/// digest is found and inserted.
///
/// # Inputs
/// - `base_hash`: Initial 64-bit digest produced by [`compute_node_hash`].
/// - `pre_order_path`: Current sibling-index path from the tree root to the node.
/// - `used_hashes`: Mutable [`HashSet`] tracking all hashes already assigned in the
///   current snapshot.
///
/// # Returns
/// - A 64-bit hash guaranteed to be newly inserted into `used_hashes`.
fn resolve_collision(
    base_hash: u64,
    pre_order_path: &[usize],
    used_hashes: &mut HashSet<u64>,
) -> u64 {
    if used_hashes.insert(base_hash) {
        return base_hash;
    }

    let mut counter: u32 = 1;
    loop {
        let mut hasher = Xxh3::new();
        hasher.update(&[TAG_COLLISION_SALT]);
        hasher.update(&base_hash.to_le_bytes());
        hasher.update(&(pre_order_path.len() as u32).to_le_bytes());
        for &idx in pre_order_path {
            hasher.update(&(idx as u64).to_le_bytes());
        }
        hasher.update(&counter.to_le_bytes());

        let candidate = hasher.digest();
        if used_hashes.insert(candidate) {
            return candidate;
        }
        counter = counter.saturating_add(1);
    }
}

/// Feeds a UTF-8 string slice into an [`Xxh3`] hasher with a 4-byte little-endian length
/// prefix.
///
/// Writing the byte length before the raw bytes prevents boundary-ambiguity collisions
/// when multiple variable-length strings are hashed consecutively (for example, `"ab" + "c"`
/// versus `"a" + "bc"`).
///
/// # Inputs
/// - `hasher`: Mutable [`Xxh3`] streaming hasher to update.
/// - `value`: String slice whose byte length and UTF-8 bytes are appended to the hash.
#[inline]
fn hash_str(hasher: &mut Xxh3, value: &str) {
    hasher.update(&(value.len() as u32).to_le_bytes());
    hasher.update(value.as_bytes());
}

/// Unit tests verifying [`assign_tree_hashes`] invariance across anonymous wrappers,
/// whitespace/casing normalization, volatile text edits, and identical sibling
/// disambiguation.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::Capabilities;
    use crate::node::NodeValue;

    /// Verifies that `stable_hash` remains identical across process-name casing differences,
    /// outer whitespace padding, anonymous wrapper insertion (`Group`/`Pane`), and volatile
    /// `TextField` value edits.
    ///
    /// Compares two trees under `"Code.exe"` and `"code.exe"`: Tree A places `"Save"` and
    /// `TextField` directly under `"Editor"`, while Tree B nests `"  Save  "` and the edited
    /// `TextField` inside `Group -> Pane`. Asserts both the buttons and the text fields
    /// produce matching `stable_hash` values.
    #[test]
    fn hash_is_invariant_across_anonymous_wrappers_and_text_edits() {
        // Tree A: Window -> Button("Save") + TextField(name="alice")
        let mut win_a = UiNode::new(Role::Window, Capabilities::empty());
        win_a.name = Some("Editor".into());
        let mut btn_a = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        btn_a.name = Some("Save".into());
        let mut input_a = UiNode::new(Role::TextField, Capabilities::EDITABLE);
        input_a.name = Some("alice".into());
        input_a.value = Some(NodeValue::text("alice"));
        win_a.children = vec![btn_a, input_a];

        let mut roots_a = vec![win_a];
        let mut used_a = HashSet::new();
        assign_tree_hashes(&mut roots_a, "Code.exe", &mut used_a);

        // Tree B: Window -> Group -> Pane -> Button("  Save  ") + TextField(name="alice@example.com")
        let mut win_b = UiNode::new(Role::Window, Capabilities::empty());
        win_b.name = Some("Editor".into());
        let mut group = UiNode::new(Role::Group, Capabilities::empty());
        let mut pane = UiNode::new(Role::Pane, Capabilities::empty());
        let mut btn_b = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        btn_b.name = Some("  Save  ".into());
        let mut input_b = UiNode::new(Role::TextField, Capabilities::EDITABLE);
        input_b.name = Some("alice@example.com".into());
        input_b.value = Some(NodeValue::text("alice@example.com"));
        pane.children = vec![btn_b, input_b];
        group.children = vec![pane];
        win_b.children = vec![group];

        let mut roots_b = vec![win_b];
        let mut used_b = HashSet::new();
        assign_tree_hashes(&mut roots_b, "code.exe", &mut used_b);

        let hash_btn_a = roots_a[0].children[0].stable_hash;
        let hash_btn_b = roots_b[0].children[0].children[0].children[0].stable_hash;
        assert_eq!(hash_btn_a, hash_btn_b);

        let hash_input_a = roots_a[0].children[1].stable_hash;
        let hash_input_b = roots_b[0].children[0].children[0].children[1].stable_hash;
        assert_eq!(hash_input_a, hash_input_b);
    }

    /// Verifies that identical sibling controls under the same parent receive distinct
    /// `stable_hash` values via sibling ordinal disambiguation.
    ///
    /// Hashes a window containing two clickable `"Delete"` buttons and asserts their
    /// assigned hashes differ and that `used_hashes` contains all `3` unique entries.
    #[test]
    fn identical_siblings_receive_distinct_hashes() {
        let mut win = UiNode::new(Role::Window, Capabilities::empty());
        let mut b1 = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        b1.name = Some("Delete".into());
        let mut b2 = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        b2.name = Some("Delete".into());
        win.children = vec![b1, b2];

        let mut roots = vec![win];
        let mut used = HashSet::new();
        assign_tree_hashes(&mut roots, "app", &mut used);

        assert_ne!(roots[0].children[0].stable_hash, roots[0].children[1].stable_hash);
        assert_eq!(used.len(), 3);
    }
}