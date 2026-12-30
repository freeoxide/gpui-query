//! `ResourceBucket<R>` holds everything `QueryBucket` and
//! `InfiniteQueryBucket` do identically (get-or-create, eviction, GC, bulk
//! matching, diagnostics, persistence collection).

use std::sync::Arc;

use ahash::AHashMap;
use gpui::{App, AppContext as _, Entity};

use crate::client::devtools::QueryDiagnostic;
#[cfg(feature = "persist")]
use crate::client::persist::{PersistFilter, PersistedEntry, SerializerRegistry};
use crate::core::{
    CachePolicy, InfiniteQueryResource, QueryKey, QueryKeyFilter, QueryResource, QueryStatus,
    RequestId, RequestPolicy,
};

use super::types::{
    BucketEntry, DEFAULT_MAX_ENTRIES, EVICTION_BATCH_DIVISOR, MIN_GC_TIME_MS, SUCCESS_GC_MULTIPLIER,
};
use crate::client::time::current_time_ms;

/// Runs GC every this many resource operations, so it fires in production
/// without anyone calling `gc()` by hand.
pub(crate) const GC_INTERVAL: usize = 64;

/// The resource surface `ResourceBucket` needs for both query kinds;
/// prefixed names keep the delegating impls unambiguous.
pub(crate) trait BucketResource {
    fn new_resource(
        key: QueryKey,
        cache_policy: CachePolicy,
        request_policy: RequestPolicy,
    ) -> Self;
    fn resource_status(&self) -> QueryStatus;
    fn resource_is_loading(&self) -> bool;
    fn resource_active_request_id(&self) -> Option<RequestId>;
    fn resource_last_updated(&self) -> Option<u64>;
    fn resource_cache_policy(&self) -> CachePolicy;
    fn set_resource_cache_policy(&mut self, policy: CachePolicy);
    fn set_resource_request_policy(&mut self, policy: RequestPolicy);
    fn resource_cache_age_ms(&self, now_ms: u64) -> Option<u64>;
    fn resource_cache_hits(&self) -> u64;
    fn resource_retry_count(&self) -> u32;
    /// Counts data writes; persistence collection skips entries whose epoch
    /// is unchanged since the last flush.
    #[cfg(feature = "persist")]
    fn resource_data_epoch(&self) -> u64;
    fn resource_invalidate(&mut self);
    fn resource_reset(&mut self);
    fn resource_cancel_inflight(&mut self);
    /// Whether a new view can pick up a settled resource only the cache holds.
    fn reusable_when_unheld(&self, now_ms: u64) -> bool;
}

impl<T: 'static, E: 'static> BucketResource for QueryResource<T, E> {
    fn new_resource(
        key: QueryKey,
        cache_policy: CachePolicy,
        request_policy: RequestPolicy,
    ) -> Self {
        Self::new(key, cache_policy, request_policy)
    }
    fn resource_status(&self) -> QueryStatus {
        self.status()
    }
    fn resource_is_loading(&self) -> bool {
        self.is_loading()
    }
    fn resource_active_request_id(&self) -> Option<RequestId> {
        self.active_request_id()
    }
    fn resource_last_updated(&self) -> Option<u64> {
        self.last_updated_at_ms()
    }
    fn resource_cache_policy(&self) -> CachePolicy {
        self.cache_policy()
    }
    fn set_resource_cache_policy(&mut self, policy: CachePolicy) {
        self.set_cache_policy(policy);
    }
    fn set_resource_request_policy(&mut self, policy: RequestPolicy) {
        self.set_request_policy(policy);
    }
    fn resource_cache_age_ms(&self, now_ms: u64) -> Option<u64> {
        self.cache_age_ms(now_ms)
    }
    fn resource_cache_hits(&self) -> u64 {
        self.cache_hits()
    }
    fn resource_retry_count(&self) -> u32 {
        self.retry_count()
    }
    #[cfg(feature = "persist")]
    fn resource_data_epoch(&self) -> u64 {
        self.data_epoch()
    }
    fn resource_invalidate(&mut self) {
        self.invalidate();
    }
    fn resource_reset(&mut self) {
        self.reset();
    }
    fn resource_cancel_inflight(&mut self) {
        self.cancel_inflight();
    }
    fn reusable_when_unheld(&self, _now_ms: u64) -> bool {
        self.status() != QueryStatus::Success || self.cache_policy() != CachePolicy::NoCache
    }
}

impl<T: 'static, E: 'static> BucketResource for InfiniteQueryResource<T, E> {
    fn new_resource(
        key: QueryKey,
        cache_policy: CachePolicy,
        request_policy: RequestPolicy,
    ) -> Self {
        Self::new(key, cache_policy, request_policy)
    }
    fn resource_status(&self) -> QueryStatus {
        self.status()
    }
    fn resource_is_loading(&self) -> bool {
        self.is_loading()
    }
    fn resource_active_request_id(&self) -> Option<RequestId> {
        self.active_request_id()
    }
    fn resource_last_updated(&self) -> Option<u64> {
        self.last_updated_at_ms()
    }
    fn resource_cache_policy(&self) -> CachePolicy {
        self.cache_policy()
    }
    fn set_resource_cache_policy(&mut self, policy: CachePolicy) {
        self.set_cache_policy(policy);
    }
    fn set_resource_request_policy(&mut self, policy: RequestPolicy) {
        self.set_request_policy(policy);
    }
    fn resource_cache_age_ms(&self, now_ms: u64) -> Option<u64> {
        self.cache_age_ms(now_ms)
    }
    fn resource_cache_hits(&self) -> u64 {
        self.cache_hits()
    }
    fn resource_retry_count(&self) -> u32 {
        self.retry_count()
    }
    #[cfg(feature = "persist")]
    fn resource_data_epoch(&self) -> u64 {
        self.data_epoch()
    }
    fn resource_invalidate(&mut self) {
        self.invalidate();
    }
    fn resource_reset(&mut self) {
        self.reset();
    }
    fn resource_cancel_inflight(&mut self) {
        self.cancel_inflight();
    }
    /// Mounting fetches only from `Idle`, so a stale or failed page list would
    /// never refresh.
    fn reusable_when_unheld(&self, now_ms: u64) -> bool {
        match self.status() {
            QueryStatus::Success => self
                .cache_age_ms(now_ms)
                .is_some_and(|age_ms| self.cache_policy().is_fresh(age_ms)),
            QueryStatus::Failure | QueryStatus::Cancelled => false,
            QueryStatus::Idle | QueryStatus::LoadingEmpty | QueryStatus::LoadingWithData => true,
        }
    }
}

pub(crate) struct ResourceBucket<R> {
    pub(crate) entries: AHashMap<QueryKey, BucketEntry<R>>,
    pub(crate) max_entries: usize,
    retain_unused: bool,
}

fn reuse_live_entry<R: BucketResource + 'static>(
    entry: &mut BucketEntry<R>,
    requested: (CachePolicy, RequestPolicy),
    retain: bool,
    now_ms: u64,
    cx: &mut App,
) -> Option<Entity<R>> {
    let reusable = entry.retained.as_ref().is_none_or(|entity| {
        let resource = entity.read(cx);
        if resource.resource_is_loading() {
            entry.has_running_fetch(resource.resource_active_request_id())
        } else {
            resource.reusable_when_unheld(now_ms)
        }
    });
    if !reusable {
        entry.release_unless_held();
    }
    let entity = entry.entity.upgrade()?;
    let resource = entity.read(cx);
    entry.last_updated_ms = resource.resource_last_updated();
    entry.loading = resource.resource_is_loading();
    entry.updated_at = now_ms;
    entry.retained = retain.then(|| entity.clone());
    if entry.requested != requested {
        entry.requested = requested;
        let (cache_policy, request_policy) = requested;
        entity.update(cx, |resource, _| {
            resource.set_resource_cache_policy(cache_policy);
            resource.set_resource_request_policy(request_policy);
        });
    }
    Some(entity)
}

impl<R: BucketResource + 'static> ResourceBucket<R> {
    pub(crate) fn with_retention(retain_unused: bool) -> Self {
        Self {
            entries: AHashMap::new(),
            max_entries: DEFAULT_MAX_ENTRIES,
            retain_unused,
        }
    }

    pub(crate) fn get_or_create(
        &mut self,
        key: QueryKey,
        cache_policy: CachePolicy,
        request_policy: RequestPolicy,
        cx: &mut App,
    ) -> Entity<R> {
        self.get_or_create_impl(key, (cache_policy, request_policy), cx, false)
            .0
    }

    /// Mints the next `RequestId` from the entry's sequencer in the same
    /// lookup.
    pub(crate) fn get_or_create_with_request_id(
        &mut self,
        key: QueryKey,
        cache_policy: CachePolicy,
        request_policy: RequestPolicy,
        cx: &mut App,
    ) -> (Entity<R>, RequestId) {
        let (entity, request_id) =
            self.get_or_create_impl(key, (cache_policy, request_policy), cx, true);
        (
            entity,
            request_id.expect("impl inserts the entry before returning"),
        )
    }

    /// Live entries refresh differing policies in place; a dead weak
    /// reference is overwritten in place (length unchanged, no eviction),
    /// while a vacant insert at capacity makes room first.
    fn get_or_create_impl(
        &mut self,
        key: QueryKey,
        requested: (CachePolicy, RequestPolicy),
        cx: &mut App,
        mint_request_id: bool,
    ) -> (Entity<R>, Option<RequestId>) {
        let now_ms = current_time_ms();
        let (cache_policy, request_policy) = requested;
        let retain = self.retain_unused && cache_policy != CachePolicy::NoCache;
        if let Some(entry) = self.entries.get_mut(&key) {
            if let Some(entity) = reuse_live_entry(entry, requested, retain, now_ms, cx) {
                let request_id = mint_request_id.then(|| entry.sequencer.next_request());
                return (entity, request_id);
            }
        } else if self.entries.len() >= self.max_entries {
            self.make_room(cx);
        }

        let mut sequencer = crate::core::RequestSequencer::new();
        let request_id = mint_request_id.then(|| sequencer.next_request());
        let entity = cx.new(|_| R::new_resource(key.clone(), cache_policy, request_policy));
        self.entries.insert(
            key,
            BucketEntry {
                entity: entity.downgrade(),
                retained: retain.then(|| entity.clone()),
                fetch: None,
                requested,
                sequencer,
                updated_at: now_ms,
                last_updated_ms: None,
                loading: false,
            },
        );
        (entity, request_id)
    }

    /// Collected entries go first, then a batch of unused ones oldest first.
    /// Entries in use go only when nothing else brings the bucket under its
    /// cap, and never while loading.
    fn make_room(&mut self, cx: &App) {
        let mut candidates: Vec<(u64, QueryKey)> = Vec::new();
        self.entries.retain(|key, entry| {
            let Some(entity) = entry.entity.upgrade() else {
                return false;
            };
            let resource = entity.read(cx);
            entry.loading = resource.resource_is_loading();
            entry.last_updated_ms = resource.resource_last_updated();
            if !entry.loading || !entry.has_running_fetch(resource.resource_active_request_id()) {
                candidates.push((entry.recency(), key.clone()));
            }
            true
        });

        let excess = (self.entries.len() + 1).saturating_sub(self.max_entries);
        if excess == 0 {
            return;
        }

        candidates.sort_unstable_by_key(|(recency, _)| *recency);

        let batch = excess.max(self.max_entries / EVICTION_BATCH_DIVISOR);
        let mut evicted = 0;
        let mut in_use = Vec::new();
        for (_, key) in candidates {
            if evicted == batch {
                return;
            }
            let Some(entry) = self.entries.get_mut(&key) else {
                continue;
            };
            if !entry.release_unless_held() {
                self.entries.remove(&key);
                evicted += 1;
            } else if !entry.loading {
                in_use.push(key);
            }
        }
        if evicted < excess {
            for key in in_use.iter().take(batch - evicted) {
                self.entries.remove(key);
            }
        }
    }

    pub(crate) fn get(&self, key: &QueryKey) -> Option<Entity<R>> {
        self.entries.get(key).and_then(|e| e.entity.upgrade())
    }

    pub(crate) fn sequencer_mut(
        &mut self,
        key: &QueryKey,
    ) -> Option<&mut crate::core::RequestSequencer> {
        self.entries.get_mut(key).map(|e| &mut e.sequencer)
    }

    /// The caller keeps the token for as long as it will complete the request.
    pub(crate) fn track_fetch(&mut self, key: &QueryKey, request_id: RequestId) -> Arc<()> {
        let token = Arc::new(());
        if let Some(entry) = self.entries.get_mut(key) {
            entry.fetch = Some((request_id, Arc::downgrade(&token)));
        }
        token
    }

    pub(crate) fn retains_any(&self) -> bool {
        self.entries.values().any(|entry| entry.retained.is_some())
    }

    pub(crate) fn all_entities(&self) -> Vec<Entity<R>> {
        self.entries
            .values()
            .filter_map(|e| e.entity.upgrade())
            .collect()
    }

    /// Collects matching entities up front, then runs `action` on each
    /// outside the map borrow. GPUI defers observer effects to the
    /// outermost update, so no action can re-enter this bucket mid-loop.
    pub(crate) fn for_each_matching_entry(
        &mut self,
        filter: &QueryKeyFilter,
        cx: &mut App,
        mut action: impl FnMut(&Entity<R>, &mut App),
    ) {
        let entities: Vec<Entity<R>> = match filter {
            QueryKeyFilter::Exact(key) => self
                .entries
                .get(*key)
                .and_then(|entry| entry.entity.upgrade())
                .into_iter()
                .collect(),
            _ => self
                .entries
                .iter()
                .filter(|(key, _)| filter.matches(key))
                .filter_map(|(_, entry)| entry.entity.upgrade())
                .collect(),
        };

        for entity in &entities {
            action(entity, cx);
        }
    }

    /// Observers fire only from `cx.notify()` inside the update closure, so
    /// mutating bulk ops notify and the observer dedup suppresses no-change
    /// wakes.
    pub(crate) fn invalidate_matching(&mut self, filter: &QueryKeyFilter, cx: &mut App) {
        self.for_each_matching_entry(filter, cx, |entity, cx| {
            let needs_invalidate = entity.read_with(cx, |r, _| r.resource_last_updated().is_some());
            if needs_invalidate {
                entity.update(cx, |resource, _| resource.resource_invalidate());
            }
        });
    }

    pub(crate) fn reset_matching(&mut self, filter: &QueryKeyFilter, cx: &mut App) {
        let mut reset_any = false;
        self.for_each_matching_entry(filter, cx, |entity, cx| {
            reset_any = true;
            entity.update(cx, |resource, cx| {
                resource.resource_reset();
                cx.notify();
            });
        });
        #[cfg(feature = "persist")]
        if reset_any {
            cx.default_global::<crate::client::CacheMutation>();
        }
        #[cfg(not(feature = "persist"))]
        let _ = reset_any;
    }

    /// Gates on the authoritative `is_loading()` read: the entry mirror
    /// could be stale and skip an in-flight cancel.
    pub(crate) fn cancel_matching(&mut self, filter: &QueryKeyFilter, cx: &mut App) {
        self.for_each_matching_entry(filter, cx, |entity, cx| {
            if entity.read_with(cx, |r, _| r.resource_is_loading()) {
                entity.update(cx, |resource, cx| {
                    resource.resource_cancel_inflight();
                    cx.notify();
                });
            }
        });
    }

    pub(crate) fn remove_matching(&mut self, filter: &QueryKeyFilter) {
        match filter {
            QueryKeyFilter::Exact(key) => {
                self.entries.remove(*key);
            }
            _ => self.entries.retain(|k, _| !filter.matches(k)),
        }
    }

    /// Entries in use always survive. Unused ones are released once untouched
    /// for `gc_time_ms` (`SUCCESS_GC_MULTIPLIER` times that for `Success` and
    /// loading), or later while a stale-while-revalidate policy can serve them.
    pub(crate) fn gc(&mut self, now_ms: u64, gc_time_ms: u64, cx: &App) {
        let gc_threshold = gc_time_ms.max(MIN_GC_TIME_MS);
        let success_threshold = gc_threshold.saturating_mul(SUCCESS_GC_MULTIPLIER as u64);

        self.entries.retain(|_key, entry| {
            let Some(entity) = entry.entity.upgrade() else {
                return false;
            };
            let resource = entity.read(cx);
            entry.last_updated_ms = resource.resource_last_updated();
            entry.loading = resource.resource_is_loading();

            let window_ms = match resource.resource_status() {
                QueryStatus::Idle | QueryStatus::Failure | QueryStatus::Cancelled => gc_threshold,
                QueryStatus::LoadingEmpty | QueryStatus::LoadingWithData => {
                    if entry.has_running_fetch(resource.resource_active_request_id()) {
                        success_threshold
                    } else {
                        0
                    }
                }
                QueryStatus::Success => {
                    let cache_policy = resource.resource_cache_policy();
                    let serves_stale = cache_policy.can_serve_stale()
                        && resource
                            .resource_cache_age_ms(now_ms)
                            .is_some_and(|age_ms| !cache_policy.is_expired(age_ms));
                    if serves_stale {
                        return true;
                    }
                    if cache_policy == CachePolicy::NoCache {
                        0
                    } else {
                        success_threshold
                    }
                }
            };
            drop(entity);

            let last_used = entry
                .last_updated_ms
                .map_or(entry.updated_at, |updated| updated.max(entry.updated_at));
            if now_ms.saturating_sub(last_used) < window_ms {
                return true;
            }
            let held = entry.release_unless_held();
            if held {
                entry.updated_at = now_ms;
            }
            held
        });
    }

    pub(crate) fn collect_diagnostics_into(
        &self,
        now_ms: u64,
        cx: &App,
        out: &mut Vec<QueryDiagnostic>,
    ) {
        for (key, entry) in &self.entries {
            let Some(entity) = entry.entity.upgrade() else {
                continue;
            };
            let resource = entity.read(cx);
            out.push(QueryDiagnostic {
                key: key.to_path(),
                status: resource.resource_status(),
                cache_policy: resource.resource_cache_policy().label(),
                cache_age_ms: resource.resource_cache_age_ms(now_ms),
                cache_hits: resource.resource_cache_hits(),
                retry_count: resource.resource_retry_count(),
            });
        }
    }

    #[cfg(feature = "persist")]
    pub(crate) fn collect_key_status_into(&self, cx: &App, out: &mut Vec<(String, QueryStatus)>) {
        for (key, entry) in &self.entries {
            let Some(entity) = entry.entity.upgrade() else {
                continue;
            };
            let resource = entity.read(cx);
            out.push((key.to_path(), resource.resource_status()));
        }
    }

    /// Filter, max-age, and the caller's last-flushed epochs all run before the
    /// serializer so skipped entries cost nothing. Only `Success` entries are
    /// collected; epoch matches come back as reused paths, not re-serialized.
    #[cfg(feature = "persist")]
    pub(crate) fn collect_persistable_into<S>(
        &self,
        cx: &App,
        collect: &PersistCollect<'_>,
        out: &mut PersistCollectOut,
        value_of: impl Fn(&R) -> Option<&S>,
    ) where
        S: 'static,
    {
        use crate::core::QueryStatus;

        // Serializers are registered by `T` alone, not the `(T, E)` pair.
        let Some(serialize_fn) = collect.serializers.get(std::any::TypeId::of::<S>()) else {
            return;
        };
        for (key, entry) in &self.entries {
            if !collect.filter.matches(key) {
                continue;
            }
            let Some(entity) = entry.entity.upgrade() else {
                continue;
            };
            let resource = entity.read(cx);
            if resource.resource_status() != QueryStatus::Success {
                continue;
            }
            let cached_at = resource.resource_last_updated().unwrap_or(collect.now_ms);
            if collect.max_age_ms > 0
                && collect.now_ms.saturating_sub(cached_at) > collect.max_age_ms
            {
                continue;
            }
            let Some(value_ref) = value_of(resource) else {
                continue;
            };
            let path = key.to_path();
            // Epochs restart at 0 on a recreated entry, so identity rides
            // alongside the epoch in the flush gate.
            let identity = (entity.entity_id(), resource.resource_data_epoch());
            if collect.flushed.get(&path) == Some(&identity) {
                out.reused.push(path);
                continue;
            }
            // Downcast failure is unreachable by construction; skip rather than persist junk.
            let Some(value) = serialize_fn(value_ref as &dyn std::any::Any) else {
                continue;
            };
            out.fresh.push(PersistCollected {
                key: key.clone(),
                path,
                entity_id: identity.0,
                epoch: identity.1,
                entry: PersistedEntry {
                    value,
                    cached_at,
                    cache_policy: resource.resource_cache_policy(),
                    meta: None,
                },
            });
        }
    }
}

/// One live persistable entry produced by
/// [`ResourceBucket::collect_persistable_into`].
#[cfg(feature = "persist")]
pub(crate) struct PersistCollected {
    pub(crate) key: QueryKey,
    pub(crate) path: String,
    pub(crate) entity_id: gpui::EntityId,
    pub(crate) epoch: u64,
    pub(crate) entry: PersistedEntry,
}

/// Per-sweep output: freshly serialized entries plus the paths of live
/// entries reused from the persist driver's store.
#[cfg(feature = "persist")]
#[derive(Default)]
pub(crate) struct PersistCollectOut {
    pub(crate) fresh: Vec<PersistCollected>,
    pub(crate) reused: Vec<String>,
}

/// Per-sweep inputs for [`ResourceBucket::collect_persistable_into`];
/// `flushed` maps paths to the owning entity id and data epoch at their
/// last flush.
#[cfg(feature = "persist")]
pub(crate) struct PersistCollect<'a> {
    serializers: &'a SerializerRegistry,
    filter: &'a PersistFilter,
    now_ms: u64,
    max_age_ms: u64,
    flushed: &'a std::collections::HashMap<String, (gpui::EntityId, u64)>,
}

#[cfg(feature = "persist")]
impl<'a> PersistCollect<'a> {
    pub(crate) fn new(
        serializers: &'a SerializerRegistry,
        filter: &'a PersistFilter,
        now_ms: u64,
        max_age_ms: u64,
        flushed: &'a std::collections::HashMap<String, (gpui::EntityId, u64)>,
    ) -> Self {
        Self {
            serializers,
            filter,
            now_ms,
            max_age_ms,
            flushed,
        }
    }
}