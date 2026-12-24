use std::sync::Weak;

use gpui::{Entity, WeakEntity};

use crate::core::{CachePolicy, RequestId, RequestPolicy, RequestSequencer};

/// A `gc_time_ms` below this floor would evict every unused `Idle`/`Failure`
/// resource on every GC pass (unsigned ages always satisfy `age >= 0`).
pub(crate) const MIN_GC_TIME_MS: u64 = 1_000;

/// Soft cap per bucket: oldest settled entries are evicted at the cap; a bucket
/// whose entries are all loading may exceed it until entries settle.
pub(crate) const DEFAULT_MAX_ENTRIES: usize = 10_000;

/// Successful data outlives transient failures by this multiple of
/// `gc_time_ms`.
pub(crate) const SUCCESS_GC_MULTIPLIER: u32 = 2;

/// An eviction pass frees up to `max_entries / EVICTION_BATCH_DIVISOR` unused
/// entries, so inserts at the cap do not each pay for a full scan.
pub(crate) const EVICTION_BATCH_DIVISOR: usize = 64;

/// `updated_at` is the last bucket access; the mirrors are refreshed wherever
/// the bucket already reads the entity.
pub(crate) struct BucketEntry<R> {
    pub entity: WeakEntity<R>,
    /// Keeps the resource alive between views until GC releases it.
    pub(crate) retained: Option<Entity<R>>,
    /// The last tracked fetch; the token dies with whatever was running it.
    pub(crate) fetch: Option<(RequestId, Weak<()>)>,
    /// What callers last asked for; the resource may carry a server override.
    pub(crate) requested: (CachePolicy, RequestPolicy),
    pub sequencer: RequestSequencer,
    pub(crate) updated_at: u64,
    pub(crate) last_updated_ms: Option<u64>,
    pub(crate) loading: bool,
}

impl<R: 'static> BucketEntry<R> {
    /// Drops the bucket's own handle unless something else holds the entity;
    /// returns whether it is still held. GPUI exposes no strong count, so the
    /// caller must not own a handle to the same entity.
    pub(crate) fn release_unless_held(&mut self) -> bool {
        let was_retained = self.retained.take().is_some();
        let Some(entity) = self.entity.upgrade() else {
            return false;
        };
        if was_retained {
            self.retained = Some(entity);
        }
        true
    }

    pub(crate) fn has_running_fetch(&self, active: Option<RequestId>) -> bool {
        self.fetch
            .as_ref()
            .is_some_and(|(id, token)| Some(*id) == active && token.strong_count() > 0)
    }

    pub(crate) fn recency(&self) -> u64 {
        self.last_updated_ms.unwrap_or(self.updated_at)
    }
}
