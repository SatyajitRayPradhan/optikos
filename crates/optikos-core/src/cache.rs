use std::collections::{HashMap, VecDeque};

use crate::error::{OptikosError, OptikosResult};
use crate::node::UiNode;
use crate::query::NodeTarget;
use crate::snapshot::UiSnapshot;

/// Default maximum number of historical `UiSnapshot` instances retained in the
/// bounded session ring buffer (SPEC §5.4.A).
pub const DEFAULT_SNAPSHOT_RING_CAPACITY: usize = 8;

/// Hard upper bound on retained snapshots preventing unbounded memory growth.
pub const MAX_SNAPSHOT_RING_CAPACITY: usize = 64;

#[derive(Debug, Clone)]
struct CachedSnapshot {
    snapshot: UiSnapshot,
    by_ref: HashMap<u32, UiNode>,
    by_hash: HashMap<u64, UiNode>,
}

impl CachedSnapshot {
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

/// Bounded ring-buffer registry indexing captured `UiSnapshot` instances by
/// `(snapshot_id, ref_id)` and deterministic 64-bit `stable_hash` (SPEC §5.4).
#[derive(Debug)]
pub struct HandleRegistry {
    capacity: usize,
    ring: VecDeque<CachedSnapshot>,
}

impl Default for HandleRegistry {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_SNAPSHOT_RING_CAPACITY)
    }
}

impl HandleRegistry {
    /// Creates a new `HandleRegistry` retaining up to `capacity` snapshots (`1..=64`).
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        let bounded = capacity.clamp(1, MAX_SNAPSHOT_RING_CAPACITY);
        Self {
            capacity: bounded,
            ring: VecDeque::with_capacity(bounded),
        }
    }

    /// Inserts a newly captured `UiSnapshot` as the latest active snapshot, evicting
    /// the oldest entry if the ring buffer is at capacity.
    pub fn insert(&mut self, snapshot: UiSnapshot) {
        if self.ring.len() == self.capacity {
            self.ring.pop_front();
        }
        self.ring.push_back(CachedSnapshot::from_snapshot(snapshot));
    }

    /// Returns a reference to the most recently captured `UiSnapshot`, if any.
    #[must_use]
    pub fn latest(&self) -> Option<&UiSnapshot> {
        self.ring.back().map(|entry| &entry.snapshot)
    }

    /// Returns the `snapshot_id` of the most recently captured snapshot, if any.
    #[must_use]
    pub fn latest_snapshot_id(&self) -> Option<u64> {
        self.latest().map(|s| s.snapshot_id)
    }

    /// Looks up a previously captured snapshot by its monotonic `snapshot_id`.
    #[must_use]
    pub fn get_snapshot(&self, snapshot_id: u64) -> Option<&UiSnapshot> {
        self.ring
            .iter()
            .rev()
            .find(|entry| entry.snapshot.snapshot_id == snapshot_id)
            .map(|entry| &entry.snapshot)
    }

    /// Returns the number of snapshots currently held in the ring buffer.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ring.len()
    }

    /// Returns `true` if no snapshots are currently cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }

    /// Evicts all cached snapshots and lookup indices immediately (SPEC §5.4.A).
    pub fn clear(&mut self) {
        self.ring.clear();
    }

    /// Resolves a `NodeTarget` against the latest cached snapshot, enforcing
    /// `expected_snapshot_id` freshness for ephemeral `@ref` targets and
    /// `allow_first_match` disambiguation for `SelectorQuery` targets (SPEC §5.1, §5.4.B).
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

    /// Looks up the historical `stable_hash` associated with `(snapshot_id, ref_id)` so a
    /// caller recovering from `OptikosError::StaleRef` can re-anchor via `#stable_hash` (SPEC §5.4.B).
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::Capabilities;
    use crate::query::SelectorQuery;
    use crate::role::Role;
    use crate::snapshot::CaptureScope;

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