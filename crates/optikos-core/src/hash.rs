use std::collections::{HashMap, HashSet};

use xxhash_rust::xxh3::Xxh3;

use crate::node::UiNode;
use crate::role::Role;

/// Field-delimiter tags preventing hash collisions across concatenated variable-length
/// strings in canonical `XXH3_64` input tuples (SPEC §5.2.A).
const TAG_PROCESS: u8 = 0x01;
const TAG_ANCESTOR: u8 = 0x02;
const TAG_ROLE: u8 = 0x03;
const TAG_AUTOMATION_ID: u8 = 0x04;
const TAG_STATIC_NAME: u8 = 0x05;
const TAG_SIBLING_ORDINAL: u8 = 0x06;
const TAG_COLLISION_SALT: u8 = 0xFF;

/// Normalizes an accessible label or process name for deterministic hashing by
/// trimming outer whitespace and collapsing internal ASCII whitespace runs into single spaces.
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

/// Assigns deterministic 64-bit `stable_hash` values across an entire post-pruning
/// window subtree, enforcing 100% per-snapshot uniqueness via deterministic collision
/// salting (SPEC §5.2).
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

#[inline]
fn hash_str(hasher: &mut Xxh3, value: &str) {
    hasher.update(&(value.len() as u32).to_le_bytes());
    hasher.update(value.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::Capabilities;
    use crate::node::NodeValue;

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