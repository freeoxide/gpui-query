use std::any::TypeId;

use gpui::{App, Entity};

use crate::client::erased::{ErasedBucket, ErasedMutationBucket};
use crate::client::infinite_bucket::InfiniteQueryBucket;
use crate::client::mutation_bucket::MutationBucket;
use crate::core::{
    CachePolicy, InfiniteQueryResource, MutationResource, QueryKey, QueryKeyFilter, RequestPolicy,
};

use super::QueryClient;

impl QueryClient {
    pub fn infinite_resource<T: Clone + Send + Sync + 'static, E: Clone + Send + Sync + 'static>(
        &mut self,
        key: impl Into<QueryKey>,
        cx: &mut App,
    ) -> Entity<InfiniteQueryResource<T, E>> {
        self.infinite_resource_with_policies::<T, E>(
            key,
            self.default_cache_policy,
            self.default_request_policy,
            cx,
        )
    }

    pub fn infinite_resource_with_policies<
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    >(
        &mut self,
        key: impl Into<QueryKey>,
        cache_policy: CachePolicy,
        request_policy: RequestPolicy,
        cx: &mut App,
    ) -> Entity<InfiniteQueryResource<T, E>> {
        self.maybe_opportunistic_gc(cx);
        self.ensure_gc_timer(cx);
        let retain_unused = self.gc_time_ms > 0;
        let fresh = || InfiniteQueryBucket::<T, E>::with_retention(retain_unused);
        let bucket = self
            .infinite_buckets
            .entry(TypeId::of::<(T, E)>())
            .or_insert_with(|| Box::new(fresh()));

        let typed = Self::bucket_or_recreate(bucket, fresh);
        typed.get_or_create(key.into(), cache_policy, request_policy, cx)
    }

    pub fn infinite_query<T: Clone + Send + Sync + 'static, E: Clone + Send + Sync + 'static>(
        &self,
        key: &QueryKey,
    ) -> Option<Entity<InfiniteQueryResource<T, E>>> {
        let type_id = TypeId::of::<(T, E)>();
        self.infinite_buckets
            .get(&type_id)
            .and_then(|b| b.as_any().downcast_ref::<InfiniteQueryBucket<T, E>>())
            .and_then(|b| b.get(key))
    }

    pub fn next_request_id_for_infinite_key<
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    >(
        &mut self,
        key: &QueryKey,
    ) -> Option<crate::core::RequestId> {
        let type_id = TypeId::of::<(T, E)>();
        let bucket = self.infinite_buckets.get_mut(&type_id)?;
        let retain_unused = self.gc_time_ms > 0;
        let typed = Self::bucket_or_recreate(bucket, || {
            InfiniteQueryBucket::<T, E>::with_retention(retain_unused)
        });
        typed
            .sequencer_mut(key)
            .map(crate::core::RequestSequencer::next_request)
    }

    #[cfg(feature = "hook")]
    pub(crate) fn track_infinite_fetch<
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    >(
        &mut self,
        key: &QueryKey,
        request_id: crate::core::RequestId,
    ) -> std::sync::Arc<()> {
        self.infinite_buckets
            .get_mut(&TypeId::of::<(T, E)>())
            .and_then(|b| b.as_any_mut().downcast_mut::<InfiniteQueryBucket<T, E>>())
            .map(|b| b.track_fetch(key, request_id))
            .unwrap_or_default()
    }

    pub fn all_infinite_queries<
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    >(
        &self,
    ) -> Vec<Entity<InfiniteQueryResource<T, E>>> {
        let type_id = TypeId::of::<(T, E)>();
        self.infinite_buckets
            .get(&type_id)
            .and_then(|b| b.as_any().downcast_ref::<InfiniteQueryBucket<T, E>>())
            .map(InfiniteQueryBucket::all_entities)
            .unwrap_or_default()
    }

    pub fn register_mutation<
        V: Clone + Send + Sync + 'static,
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    >(
        &mut self,
        entity: &Entity<MutationResource<V, T, E>>,
        cx: &App,
    ) {
        self.maybe_opportunistic_gc(cx);
        let type_id = TypeId::of::<(V, T, E)>();
        let bucket = self
            .mutation_buckets
            .entry(type_id)
            .or_insert_with(|| Box::new(MutationBucket::<V, T, E>::new()));

        let now_ms = crate::client::time::current_time_ms();
        let typed = Self::mutation_bucket_or_recreate::<V, T, E>(bucket);
        typed.insert(entity, now_ms, cx);
    }

    pub fn all_mutations<
        V: Clone + Send + Sync + 'static,
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    >(
        &self,
    ) -> Vec<Entity<MutationResource<V, T, E>>> {
        let type_id = TypeId::of::<(V, T, E)>();
        self.mutation_buckets
            .get(&type_id)
            .and_then(|b| b.as_any().downcast_ref::<MutationBucket<V, T, E>>())
            .map(MutationBucket::all_entities)
            .unwrap_or_default()
    }

    fn for_each_query_bucket_mut(&mut self, mut f: impl FnMut(&mut dyn ErasedBucket)) {
        for bucket in self.buckets.values_mut() {
            f(bucket.as_mut());
        }
        for bucket in self.infinite_buckets.values_mut() {
            f(bucket.as_mut());
        }
    }

    /// Data is kept but marked stale.
    pub fn invalidate_queries(&mut self, filter: &QueryKeyFilter, cx: &mut App) {
        self.for_each_query_bucket_mut(|b| b.invalidate_matching(filter, cx));
    }

    /// Data and status are cleared.
    pub fn reset_queries(&mut self, filter: &QueryKeyFilter, cx: &mut App) {
        self.for_each_query_bucket_mut(|b| b.reset_matching(filter, cx));
    }

    pub fn remove_queries(&mut self, filter: &QueryKeyFilter) {
        self.for_each_query_bucket_mut(|b| b.remove_matching(filter));
    }

    /// Cancels matching in-flight requests; TanStack `queryClient.cancelQueries()`.
    /// Regular queries move to `Cancelled` with data retained and no error recorded, while infinite queries clear their fetching direction and return to `Success` if pages exist or `Idle` otherwise. Late completions are ignored.
    pub fn cancel_queries(&mut self, filter: &QueryKeyFilter, cx: &mut App) {
        self.for_each_query_bucket_mut(|b| b.cancel_matching(filter, cx));
    }

    /// Same recovery contract as [`bucket_or_recreate`](Self::bucket_or_recreate),
    /// for the mutation map's trait type.
    fn mutation_bucket_or_recreate<
        V: Clone + Send + Sync + 'static,
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    >(
        bucket: &mut Box<dyn ErasedMutationBucket>,
    ) -> &mut MutationBucket<V, T, E> {
        if bucket
            .as_any_mut()
            .downcast_mut::<MutationBucket<V, T, E>>()
            .is_none()
        {
            eprintln!(
                "QueryClient: type mismatch in mutation bucket downcast for {}. \
                 Replacing with a fresh bucket.",
                std::any::type_name::<(V, T, E)>()
            );
            *bucket = Box::new(MutationBucket::<V, T, E>::new());
        }
        bucket
            .as_any_mut()
            .downcast_mut::<MutationBucket<V, T, E>>()
            .expect("MutationBucket downcast succeeds after mutation_bucket_or_recreate")
    }
}
