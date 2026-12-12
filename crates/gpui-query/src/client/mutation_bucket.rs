//! Mutations have no query key: entries are keyed by `EntityId`, and GC
//! measures recency from the completion time (insertion time for
//! mutations that never completed).

use ahash::AHashMap;
use gpui::{App, EntityId, WeakEntity};

use crate::core::{MutationResource, MutationStatus};

use super::ErasedMutationBucket;
use super::bucket::types::{DEFAULT_MAX_ENTRIES, MIN_GC_TIME_MS, SUCCESS_GC_MULTIPLIER};
use super::devtools::MutationDiagnostic;

/// Mirrors refreshed wherever the bucket already reads the entity, so
/// eviction scans cheap fields and confirms its winner with one entity read.
struct MutationEntry<V, T, E> {
    entity: WeakEntity<MutationResource<V, T, E>>,
    updated_at: u64,
    last_updated_ms: Option<u64>,
    loading: bool,
}

pub struct MutationBucket<V, T, E> {
    resources: AHashMap<EntityId, MutationEntry<V, T, E>>,
    /// Soft cap: oldest non-loading entry evicted at the cap, but an
    /// all-loading bucket may exceed it until entries settle.
    max_entries: usize,
}

impl<
    V: Clone + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
> MutationBucket<V, T, E>
{
    pub(crate) fn new() -> Self {
        Self {
            resources: AHashMap::new(),
            max_entries: DEFAULT_MAX_ENTRIES,
        }
    }

    /// Dead entries are age-zero candidates; a stale mirror can hide a
    /// settled or freshly completed entry, so each candidate is re-read once.
    pub(crate) fn evict_oldest(&mut self, cx: &App) -> bool {
        let mut read = std::collections::HashSet::new();
        let mut refreshed = false;
        loop {
            let target = self
                .resources
                .iter()
                .filter_map(|(id, entry)| {
                    if !entry.entity.is_upgradable() {
                        return Some((*id, 0));
                    }
                    if entry.loading {
                        return None;
                    }
                    Some((*id, entry.last_updated_ms.unwrap_or(entry.updated_at)))
                })
                .min_by_key(|&(_, age)| age);

            let Some((id, _)) = target else {
                if refreshed {
                    return false;
                }
                refreshed = true;
                let ids: Vec<EntityId> = self
                    .resources
                    .iter()
                    .filter(|(id, entry)| !read.contains(*id) && entry.entity.is_upgradable())
                    .map(|(id, _)| *id)
                    .collect();
                for id in ids {
                    let Some(entity) = self.resources.get(&id).and_then(|e| e.entity.upgrade())
                    else {
                        continue;
                    };
                    let (loading, last_updated) = {
                        let resource = entity.read(cx);
                        (resource.is_loading(), resource.last_updated_at_ms())
                    };
                    read.insert(id);
                    if let Some(entry) = self.resources.get_mut(&id) {
                        entry.loading = loading;
                        entry.last_updated_ms = last_updated;
                    }
                }
                continue;
            };

            let Some(entry) = self.resources.get(&id) else {
                return false;
            };
            if !entry.entity.is_upgradable() || read.contains(&id) {
                self.resources.remove(&id);
                return true;
            }
            let Some(entity) = entry.entity.upgrade() else {
                self.resources.remove(&id);
                return true;
            };
            let mirror_last = entry.last_updated_ms;
            let (loading, last_updated) = {
                let resource = entity.read(cx);
                (resource.is_loading(), resource.last_updated_at_ms())
            };
            read.insert(id);
            if loading {
                if let Some(entry) = self.resources.get_mut(&id) {
                    entry.loading = true;
                    entry.last_updated_ms = last_updated;
                }
                continue;
            }
            let newer =
                last_updated.is_some_and(|live| mirror_last.is_none_or(|mirror| live > mirror));
            if newer {
                if let Some(entry) = self.resources.get_mut(&id) {
                    entry.last_updated_ms = last_updated;
                }
                continue;
            }
            self.resources.remove(&id);
            return true;
        }
    }

    pub(crate) fn insert(
        &mut self,
        entity: &gpui::Entity<MutationResource<V, T, E>>,
        now_ms: u64,
        cx: &App,
    ) {
        let (loading, last_updated_ms) = {
            let resource = entity.read(cx);
            (resource.is_loading(), resource.last_updated_at_ms())
        };
        let entity_id = entity.entity_id();
        if let Some(entry) = self.resources.get_mut(&entity_id) {
            entry.updated_at = now_ms;
            entry.last_updated_ms = last_updated_ms;
            entry.loading = loading;
            return;
        }

        while self.resources.len() >= self.max_entries && self.evict_oldest(cx) {}

        self.resources.insert(
            entity_id,
            MutationEntry {
                entity: entity.downgrade(),
                updated_at: now_ms,
                last_updated_ms,
                loading,
            },
        );
    }

    pub(crate) fn all_entities(&self) -> Vec<gpui::Entity<MutationResource<V, T, E>>> {
        self.resources
            .values()
            .filter_map(|e| e.entity.upgrade())
            .collect()
    }
}

impl<
    V: Clone + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
> ErasedMutationBucket for MutationBucket<V, T, E>
{
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    /// Loading always survives; `Success` survives
    /// `SUCCESS_GC_MULTIPLIER * gc_time_ms`, other statuses survive
    /// `gc_time_ms`. Dead weak refs are dropped regardless of the loading mirror.
    fn gc(&mut self, now_ms: u64, gc_time_ms: u64, cx: &App) {
        let gc_threshold = gc_time_ms.max(MIN_GC_TIME_MS);
        let success_threshold = gc_threshold.saturating_mul(SUCCESS_GC_MULTIPLIER as u64);

        self.resources.retain(|_id, entry| {
            let Some(entity) = entry.entity.upgrade() else {
                return false;
            };

            let resource = entity.read(cx);
            let last_updated = resource.last_updated_at_ms();
            entry.last_updated_ms = last_updated;
            entry.loading = resource.is_loading();

            if entry.loading {
                return true;
            }

            let threshold = match resource.status() {
                MutationStatus::Success => success_threshold,
                MutationStatus::Idle | MutationStatus::Failure => gc_threshold,
                MutationStatus::Loading => return true,
            };

            let base = last_updated.unwrap_or(entry.updated_at);
            now_ms.saturating_sub(base) < threshold
        });
    }

    fn count(&self) -> usize {
        self.resources.len()
    }

    fn collect_diagnostics_into(&self, cx: &App, out: &mut Vec<MutationDiagnostic>) {
        for entry in self.resources.values() {
            let Some(entity) = entry.entity.upgrade() else {
                continue;
            };
            let resource = entity.read(cx);
            out.push(MutationDiagnostic {
                key: resource.key().map(|k| k.to_path()),
                status: resource.status(),
                retry_count: resource.retry_count(),
            });
        }
    }

    #[cfg(feature = "persist")]
    fn collect_key_status_into(&self, cx: &App, out: &mut Vec<(Option<String>, MutationStatus)>) {
        for entry in self.resources.values() {
            let Some(entity) = entry.entity.upgrade() else {
                continue;
            };
            let resource = entity.read(cx);
            out.push((resource.key().map(|k| k.to_path()), resource.status()));
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use crate::core::{MutationResource, QueryError, RetryPolicy};

    use super::{ErasedMutationBucket, MutationBucket};

    #[gpui::test]
    fn gc_keeps_just_cancelled_entry_with_stale_insertion(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut bucket = MutationBucket::<String, String, QueryError>::new();
            let entity = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            entity.update(cx, |m, _| m.begin("vars".to_string()));
            bucket.insert(&entity, 1_000, cx);

            entity.update(cx, |m, _| m.cancel(QueryError::cancelled("user aborted")));

            bucket.gc(1_001_000, 500_000, cx);
            assert_eq!(
                bucket.count(),
                1,
                "GC must age a cancelled mutation from its completion time, \
                 not the insertion baseline"
            );
        });
    }

    #[gpui::test]
    fn insert_drains_all_loading_overshoot_back_to_max_entries_after_completion(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            let mut bucket = MutationBucket::<String, String, QueryError>::new();
            bucket.max_entries = 2;
            let mut entities = Vec::new();
            for i in 0..4u64 {
                let entity = cx.new(|_| {
                    MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
                });
                entity.update(cx, |m, _| m.begin("vars".to_string()));
                bucket.insert(&entity, 1_000 + i * 1_000, cx);
                entities.push(entity);
            }
            assert_eq!(bucket.count(), 4);
            for entity in &entities[..3] {
                entity.update(cx, |m, _| m.complete_success("done".to_string()));
            }
            bucket.gc(5_000, 500_000, cx);
            assert_eq!(bucket.count(), 4);
            let extra = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            bucket.insert(&extra, 5_000, cx);
            assert_eq!(bucket.count(), 2);
            let tracked: Vec<_> = bucket
                .all_entities()
                .iter()
                .map(|e| e.entity_id())
                .collect();
            for entity in &entities[..3] {
                assert!(!tracked.contains(&entity.entity_id()));
            }
            assert!(tracked.contains(&entities[3].entity_id()));
            assert!(tracked.contains(&extra.entity_id()));
        });
    }

    #[gpui::test]
    fn insert_deduplicates_same_entity_and_refreshes_loading_mirror(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut bucket = MutationBucket::<String, String, QueryError>::new();
            let entity = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            bucket.insert(&entity, 1_000, cx);
            entity.update(cx, |m, _| m.begin("vars".to_string()));
            bucket.insert(&entity, 2_000, cx);
            assert_eq!(bucket.count(), 1);
            let entry = bucket.resources.values().next().expect("one entry");
            assert_eq!(entry.updated_at, 2_000);
            assert!(entry.loading);
        });
    }

    #[gpui::test]
    fn insert_dedup_after_reset_ranks_from_reregistration_time(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut bucket = MutationBucket::<String, String, QueryError>::new();
            bucket.max_entries = 2;
            let a = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            let b = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            let c = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            bucket.insert(&a, 1_000, cx);
            bucket.insert(&b, 2_000, cx);
            a.update(cx, |m, _| {
                m.begin("vars".to_string());
                m.complete_success("done".to_string());
            });
            bucket.gc(3_000, 500_000, cx);
            b.update(cx, |m, _| {
                m.begin("vars".to_string());
                m.complete_success("done".to_string());
            });
            bucket.gc(4_000, 500_000, cx);
            a.update(cx, |m, _| m.reset());
            bucket.insert(&a, 1_000, cx);
            let a_entry = bucket
                .resources
                .values()
                .find(|entry| entry.entity == a)
                .expect("re-registered A is tracked");
            assert_eq!(a_entry.last_updated_ms, None);
            assert_eq!(a_entry.updated_at, 1_000);
            bucket.insert(&c, 5_000, cx);
            assert_eq!(bucket.count(), 2);
            let tracked: Vec<_> = bucket
                .all_entities()
                .iter()
                .map(|e| e.entity_id())
                .collect();
            assert!(!tracked.contains(&a.entity_id()), "reset A evicted first");
            assert!(tracked.contains(&b.entity_id()), "completed B survives");
            assert!(tracked.contains(&c.entity_id()), "new C survives");
        });
    }

    #[gpui::test]
    fn insert_drains_settled_overshoot_without_gc(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut bucket = MutationBucket::<String, String, QueryError>::new();
            bucket.max_entries = 2;
            let mut entities = Vec::new();
            for i in 0..4u64 {
                let entity = cx.new(|_| {
                    MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
                });
                entity.update(cx, |m, _| m.begin("vars".to_string()));
                bucket.insert(&entity, 1_000 + i * 1_000, cx);
                entities.push(entity);
            }
            assert_eq!(bucket.count(), 4);
            for entity in &entities[..3] {
                entity.update(cx, |m, _| m.complete_success("done".to_string()));
            }
            let extra = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            bucket.insert(&extra, 5_000, cx);
            assert_eq!(bucket.count(), 2);
            let tracked: Vec<_> = bucket
                .all_entities()
                .iter()
                .map(|e| e.entity_id())
                .collect();
            for entity in &entities[..3] {
                assert!(!tracked.contains(&entity.entity_id()));
            }
            assert!(tracked.contains(&entities[3].entity_id()));
            assert!(tracked.contains(&extra.entity_id()));
        });
    }

    #[gpui::test]
    fn insert_dedup_after_reset_does_not_carry_previous_completion(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut bucket = MutationBucket::<String, String, QueryError>::new();
            let entity = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            bucket.insert(&entity, 1_000, cx);
            entity.update(cx, |m, _| {
                m.begin("vars".to_string());
                m.complete_success("done".to_string());
            });
            bucket.gc(2_000, 500_000, cx);
            entity.update(cx, |m, _| m.reset());
            bucket.insert(&entity, 3_000, cx);
            assert_eq!(bucket.count(), 1);
            let entry = bucket.resources.values().next().expect("one entry");
            assert_eq!(entry.last_updated_ms, None);
            assert_eq!(entry.updated_at, 3_000);
            assert!(!entry.loading);
        });
    }

    #[gpui::test]
    fn insert_dedup_without_reset_keeps_real_completion_time(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut bucket = MutationBucket::<String, String, QueryError>::new();
            let entity = cx.new(|_| {
                MutationResource::<String, String, QueryError>::new(RetryPolicy::no_retries())
            });
            bucket.insert(&entity, 1_000, cx);
            entity.update(cx, |m, _| {
                m.begin("vars".to_string());
                m.complete_success("done".to_string());
            });
            let completed_at = entity.read(cx).last_updated_at_ms();
            bucket.insert(&entity, 2_000, cx);
            let entry = bucket.resources.values().next().expect("one entry");
            assert_eq!(entry.last_updated_ms, completed_at);
            assert!(entry.last_updated_ms.is_some());
        });
    }
}
