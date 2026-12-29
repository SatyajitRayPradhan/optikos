//! Bounded ring-buffer registry for caching recent [`UiSnapshot`] instances and resolving
//! [`NodeTarget`] references.
//!
//! Indexes captured snapshots in memory by both ephemeral `(snapshot_id, ref_id)` pairs and
//! deterministic 64-bit `stable_hash` values so platform drivers can validate stale-snapshot
//! guards and look up target nodes in `O(1)` time without retaining unbounded history.

use std::collections::{HashMap, VecDeque};

use crate::error::{OptikosError, OptikosResult};
use crate::node::UiNode;
use crate::query::NodeTarget;
use crate::snapshot::UiSnapshot;

/// Default maximum number of historical [`UiSnapshot`] instances retained in the
/// bounded session ring buffer.
pub const DEFAULT_SNAPSHOT_RING_CAPACITY: usize = 8;

/// Hard upper bound on retained snapshots preventing unbounded memory growth.
pub const MAX_SNAPSHOT_RING_CAPACITY: usize = 64;

/// Internal cache entry bundling a [`UiSnapshot`] with prebuilt lookup indices.
///
/// Stores clones of every node keyed by ephemeral `ref_id` and deterministic `stable_hash`
/// to avoid repeated tree traversals during target resolution.
#[derive(Debug, Clone)]
struct CachedSnapshot {
    /// The underlying captured UI snapshot.
    snapshot: UiSnapshot,
    /// Fast lookup table mapping ephemeral snapshot `ref_id` values to cloned nodes.
    by_ref: HashMap<u32, UiNode>,
    /// Fast lookup table mapping deterministic 64-bit `stable_hash` values to cloned nodes.
    by_hash: HashMap<u64, UiNode>,
}

impl CachedSnapshot {
    /// Indexes a [`UiSnapshot`] by traversing all of its nodes once and populating both the
    /// `ref_id` and `stable_hash` lookup maps.
    ///
    /// # Inputs
    /// - `snapshot`: The [`UiSnapshot`] to store and index.
    ///
    /// # Returns
    /// - A [`CachedSnapshot`] containing the snapshot alongside populated `by_ref` and
    ///   `by_hash` hash maps.
    fn from_snapshot(snapshot: UiSnapshot) -> Self {
        let mut by_ref = HashMap::new();
        let mut by_hash = HashMap::new();

        snapshot.for_each_node(|node| {
            by_ref.insert(node.ref_id, node.clone());
            by_hash.insert(node.stable_hash, node.clone());
        });

        Self {
            snapshot,
            by_ref,
            by_hash,
        }
    }
}

/// Bounded ring-buffer registry indexing captured [`UiSnapshot`] instances by
/// `(snapshot_id, ref_id)` and deterministic 64-bit `stable_hash`.
///
/// Evicts the oldest snapshot once `capacity` is reached so memory usage remains bounded
/// across long-running automation sessions.
#[derive(Debug)]
pub struct HandleRegistry {
    /// Maximum number of snapshots retained in `ring` before evicting the oldest entry.
    capacity: usize,
    /// FIFO queue storing cached snapshots from oldest (front) to most recent (back).
    ring: VecDeque<CachedSnapshot>,
}

/// Returns a [`HandleRegistry`] initialized with [`DEFAULT_SNAPSHOT_RING_CAPACITY`].
///
/// Delegates to [`HandleRegistry::with_capacity`] so default instances retain up to `8`
/// recent snapshots before evicting older entries.
///
/// # Returns
/// - An empty [`HandleRegistry`] configured with the default ring capacity.
impl Default for HandleRegistry {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_SNAPSHOT_RING_CAPACITY)
    }
}

impl HandleRegistry {
    /// Creates a new [`HandleRegistry`] retaining up to `capacity` snapshots, clamped to
    /// `1..=MAX_SNAPSHOT_RING_CAPACITY`.
    ///
    /// Preallocates the internal [`VecDeque`] backing buffer to the clamped capacity so steady
    /// state snapshot insertion does not trigger repeated reallocations.
    ///
    /// # Inputs
    /// - `capacity`: Desired maximum number of retained snapshots (values below `1` clamp to
    ///   `1`; values above `64` clamp to `64`).
    ///
    /// # Returns
    /// - An empty [`HandleRegistry`] configured with the bounded capacity.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        let bounded = capacity.clamp(1, MAX_SNAPSHOT_RING_CAPACITY);
        Self {
            capacity: bounded,
            ring: VecDeque::with_capacity(bounded),
        }
    }

    /// Indexes and appends a newly captured [`UiSnapshot`] as the latest active snapshot.
    ///
    /// If the ring buffer is already at capacity, evicts the oldest cached snapshot from the
    /// front of the queue before pushing the newly indexed [`CachedSnapshot`] to the back.
    ///
    /// # Inputs
    /// - `&mut self`: Registry to update.
    /// - `snapshot`: Newly captured [`UiSnapshot`] to index and store.
    pub fn insert(&mut self, snapshot: UiSnapshot) {
        if self.ring.len() == self.capacity {
            self.ring.pop_front();
        }
        self.ring.push_back(CachedSnapshot::from_snapshot(snapshot));
    }

    /// Returns a reference to the most recently inserted [`UiSnapshot`], if one exists.
    ///
    /// Reads from the back of the internal ring buffer in `O(1)` time without allocating.
    ///
    /// # Inputs
    /// - `&self`: Registry to query.
    ///
    /// # Returns
    /// - `Some(&UiSnapshot)` for the latest snapshot, or `None` if the registry is empty.
    #[must_use]
    pub fn latest(&self) -> Option<&UiSnapshot> {
        self.ring.back().map(|entry| &entry.snapshot)
    }

    /// Returns the monotonic `snapshot_id` of the most recently inserted snapshot, if any.
    ///
    /// Convenience wrapper around [`HandleRegistry::latest`] for callers performing
    /// stale-snapshot guard checks or delta baseline comparisons.
    ///
    /// # Inputs
    /// - `&self`: Registry to query.
    ///
    /// # Returns
    /// - `Some(u64)` containing the latest snapshot's ID, or `None` if the registry is empty.
    #[must_use]
    pub fn latest_snapshot_id(&self) -> Option<u64> {
        self.latest().map(|s| s.snapshot_id)
    }

    /// Looks up a cached [`UiSnapshot`] by its monotonic `snapshot_id`.
    ///
    /// Scans the ring buffer in reverse chronological order (newest to oldest) so lookups for
    /// recent snapshots short-circuit quickly.
    ///
    /// # Inputs
    /// - `&self`: Registry to search.
    /// - `snapshot_id`: Monotonic snapshot identifier to match.
    ///
    /// # Returns
    /// - `Some(&UiSnapshot)` if the snapshot is still retained, or `None` if it was never
    ///   inserted or has already been evicted.
    #[must_use]
    pub fn get_snapshot(&self, snapshot_id: u64) -> Option<&UiSnapshot> {
        self.ring
            .iter()
            .rev()
            .find(|entry| entry.snapshot.snapshot_id == snapshot_id)
            .map(|entry| &entry.snapshot)
    }

    /// Returns the number of [`UiSnapshot`] entries currently retained in the ring buffer.
    ///
    /// Always satisfies `0 <= len <= self.capacity`.
    ///
    /// # Inputs
    /// - `&self`: Registry to inspect.
    ///
    /// # Returns
    /// - Count of cached snapshots currently held in memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ring.len()
    }

    /// Returns `true` if no snapshots are currently cached in this registry.
    ///
    /// Equivalent to `self.len() == 0`. Useful for guarding snapshot-dependent queries or
    /// delta calculations before the first capture completes.
    ///
    /// # Inputs
    /// - `&self`: Registry to inspect.
    ///
    /// # Returns
    /// - `true` when the ring buffer holds zero snapshots; `false` otherwise.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }

    /// Evicts all cached snapshots and their associated `ref_id`/`stable_hash` lookup indices
    /// immediately.
    ///
    /// Leaves the configured `capacity` intact so subsequent calls to
    /// [`HandleRegistry::insert`] continue using the same ring bound.
    ///
    /// # Inputs
    /// - `&mut self`: Registry to clear.
    pub fn clear(&mut self) {
        self.ring.clear();
    }

    /// Resolves a [`NodeTarget`] against the latest cached [`UiSnapshot`], enforcing
    /// `expected_snapshot_id` freshness for ephemeral `@ref` targets and `allow_first_match`
    /// disambiguation for [`SelectorQuery`] targets.
    ///
    /// Resolution behavior depends on the target variant:
    /// - [`NodeTarget::RefId`]: Rejects with [`OptikosError::StaleRef`] when
    ///   `expected_snapshot_id` is `Some(id)` and does not match the latest snapshot ID;
    ///   otherwise looks up the node in the latest `by_ref` map.
    /// - [`NodeTarget::StableHash`]: Looks up the node in the latest `by_hash` map, allowing
    ///   cross-snapshot re-anchoring without a snapshot ID guard.
    /// - [`NodeTarget::Query`]: Evaluates the selector against the latest snapshot. Returns
    ///   [`OptikosError::AmbiguousTarget`] when multiple nodes match and `allow_first_match`
    ///   is `false`; otherwise returns the first match.
    ///
    /// # Inputs
    /// - `&self`: Registry containing cached snapshots.
    /// - `target`: Target descriptor (`@ref`, `#stable_hash`, or `SelectorQuery`) to resolve.
    /// - `expected_snapshot_id`: Optional snapshot ID guard enforced for
    ///   [`NodeTarget::RefId`] lookups.
    /// - `allow_first_match`: When `true`, selects the first matching node for ambiguous
    ///   [`NodeTarget::Query`] results instead of returning an error.
    ///
    /// # Returns
    /// - `Ok(UiNode)` containing a clone of the resolved node from the latest snapshot.
    /// - `Err(OptikosError::ElementNotFound)` if the registry is empty or no matching node
    ///   exists.
    /// - `Err(OptikosError::StaleRef)` if `expected_snapshot_id` does not match the latest
    ///   snapshot.
    /// - `Err(OptikosError::AmbiguousTarget)` if a query matches multiple nodes and
    ///   `allow_first_match` is `false`.
    pub fn resolve_target(
        &self,
        target: &NodeTarget,
        expected_snapshot_id: Option<u64>,
        allow_first_match: bool,
    ) -> OptikosResult<UiNode> {
        let Some(latest) = self.ring.back() else {
            return Err(OptikosError::ElementNotFound {
                target: target.to_string(),
            });
        };

        let current_id = latest.snapshot.snapshot_id;

        match target {
            NodeTarget::RefId(ref_id) => {
                if let Some(expected_id) = expected_snapshot_id {
                    if expected_id != current_id {
                        return Err(OptikosError::StaleRef {
                            snapshot_id: expected_id,
                            ref_id: *ref_id,
                            current_snapshot_id: current_id,
                        });
                    }
                }

                latest
                    .by_ref
                    .get(ref_id)
                    .cloned()
                    .ok_or_else(|| OptikosError::ElementNotFound {
                        target: format!("@{ref_id}"),
                    })
            }

            NodeTarget::StableHash(hash) => latest
                .by_hash
                .get(hash)
                .cloned()
                .ok_or_else(|| OptikosError::ElementNotFound {
                    target: format!("#{hash:016x}"),
                }),

            NodeTarget::Query(query) => {
                let matches = query.evaluate(&latest.snapshot);
                if matches.is_empty() {
                    return Err(OptikosError::ElementNotFound {
                        target: query.raw.clone(),
                    });
                }
                if matches.len() > 1 && !allow_first_match {
                    let matched_refs = matches.iter().map(|n| n.ref_id).collect();
                    return Err(OptikosError::AmbiguousTarget {
                        query: query.raw.clone(),
                        match_count: matches.len(),
                        matched_refs,
                    });
                }
                Ok(matches[0].clone())
            }
        }
    }

    /// Looks up the historical 64-bit `stable_hash` associated with `(snapshot_id, ref_id)`
    /// in the ring buffer.
    ///
    /// Enables callers recovering from [`OptikosError::StaleRef`] to translate a stale
    /// ephemeral `@ref` back into its deterministic `#stable_hash` and re-resolve it against
    /// the latest snapshot via [`HandleRegistry::resolve_target`]. Scans the ring buffer in
    /// reverse chronological order so recent snapshots are found first.
    ///
    /// # Inputs
    /// - `&self`: Registry containing historical snapshots.
    /// - `snapshot_id`: Monotonic identifier of the historical snapshot to search.
    /// - `ref_id`: Ephemeral snapshot reference ID (`@ref`) within that snapshot.
    ///
    /// # Returns
    /// - `Some(u64)` containing the node's deterministic `stable_hash` if both the snapshot
    ///   and `ref_id` are still retained; `None` otherwise.
    #[must_use]
    pub fn lookup_historical_hash(&self, snapshot_id: u64, ref_id: u32) -> Option<u64> {
        self.ring
            .iter()
            .rev()
            .find(|entry| entry.snapshot.snapshot_id == snapshot_id)
            .and_then(|entry| entry.by_ref.get(&ref_id))
            .map(|node| node.stable_hash)
    }
}

/// Unit tests for [`HandleRegistry`] target resolution, stale-reference recovery, and
/// ambiguous-query disambiguation.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::Capabilities;
    use crate::query::SelectorQuery;
    use crate::role::Role;
    use crate::snapshot::CaptureScope;

    /// Builds a minimal synthetic [`UiSnapshot`] containing a root window (`ref_id = 1`,
    /// `stable_hash = 0x1111`) and a single clickable `"Submit"` button child with caller-chosen
    /// `btn_ref` and constant `stable_hash = 0x9999`.
    ///
    /// # Inputs
    /// - `id`: Monotonic snapshot ID (also multiplied by `1000` for the timestamp).
    /// - `btn_ref`: Ephemeral `ref_id` assigned to the `"Submit"` button in this snapshot.
    ///
    /// # Returns
    /// - A [`UiSnapshot`] suitable for testing cross-snapshot hash recovery.
    fn build_snap(id: u64, btn_ref: u32) -> UiSnapshot {
        let mut snap = UiSnapshot::new(id, 1000 * id, "windows", CaptureScope::ActiveWindow);
        let mut win = UiNode::new(Role::Window, Capabilities::empty());
        win.ref_id = 1;
        win.stable_hash = 0x1111;

        let mut btn = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        btn.ref_id = btn_ref;
        btn.stable_hash = 0x9999;
        btn.name = Some("Submit".into());

        win.children.push(btn);
        snap.roots.push(win);
        snap
    }

    /// Verifies that resolving a stale `@ref` fails with [`OptikosError::StaleRef`] and can
    /// be recovered using [`HandleRegistry::lookup_historical_hash`].
    ///
    /// Inserts snapshot `1` (button `@2`) and snapshot `2` (button `@5`), asserts that
    /// resolving `@2` with `expected_snapshot_id = Some(1)` returns `StaleRef` pointing to
    /// `current_snapshot_id = 2`, looks up the historical hash for `(1, 2)`, and confirms
    /// that resolving that hash returns `@5` from snapshot `2`.
    #[test]
    fn enforces_stale_ref_and_recovers_via_stable_hash() {
        let mut registry = HandleRegistry::with_capacity(2);
        registry.insert(build_snap(1, 2));
        registry.insert(build_snap(2, 5));

        // Stale @2 from snapshot 1 fails with StaleRef
        let stale = registry.resolve_target(&NodeTarget::RefId(2), Some(1), false);
        assert!(matches!(
            stale,
            Err(OptikosError::StaleRef {
                snapshot_id: 1,
                ref_id: 2,
                current_snapshot_id: 2,
            })
        ));

        // Re-anchor using historical hash lookup from snapshot 1 -> resolves @5 in snapshot 2
        let hash = registry.lookup_historical_hash(1, 2).unwrap();
        let resolved = registry
            .resolve_target(&NodeTarget::StableHash(hash), None, false)
            .unwrap();
        assert_eq!(resolved.ref_id, 5);
    }

    /// Verifies that ambiguous [`NodeTarget::Query`] resolution fails by default and succeeds
    /// when `allow_first_match` is enabled.
    ///
    /// Inserts a snapshot containing two clickable `"Item"` buttons (`ref_id = 2` and `3`),
    /// asserts that resolving `role=Button` with `allow_first_match = false` returns
    /// [`OptikosError::AmbiguousTarget`] with `match_count = 2`, and confirms that setting
    /// `allow_first_match = true` returns the first match (`ref_id = 2`).
    #[test]
    fn enforces_ambiguous_target_unless_allow_first_match() {
        let mut registry = HandleRegistry::default();
        let mut snap = UiSnapshot::new(1, 1000, "windows", CaptureScope::ActiveWindow);
        let mut win = UiNode::new(Role::Window, Capabilities::empty());
        win.ref_id = 1;
        win.stable_hash = 0x1;

        for idx in 2..=3 {
            let mut b = UiNode::new(Role::Button, Capabilities::CLICKABLE);
            b.ref_id = idx;
            b.stable_hash = u64::from(idx);
            b.name = Some("Item".into());
            win.children.push(b);
        }
        snap.roots.push(win);
        registry.insert(snap);

        let q = NodeTarget::Query(SelectorQuery::parse("role=Button").unwrap());
        assert!(matches!(
            registry.resolve_target(&q, None, false),
            Err(OptikosError::AmbiguousTarget { match_count: 2, .. })
        ));
        assert_eq!(
            registry.resolve_target(&q, None, true).unwrap().ref_id,
            2
        );
    }
}