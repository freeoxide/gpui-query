//! Async, value-carrying persistence for [`QueryClient`](super::QueryClient):
//! the [`Persister`] trait, the debounced [`QueryClient::persist_with`] driver,
//! [`hydrate`], and the typed serializer/deserializer registries.

use std::any::TypeId;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Poll, Waker};
use std::time::Duration;

use ahash::{AHashMap, AHashSet};
use gpui::{App, Subscription};
use serde_json::Value as JsonValue;
use thiserror::Error;

use crate::core::{CachePolicy, QueryKey};

use super::QueryClient;
use super::bucket::shared::{FlushIdentity, PersistCollectOut, PersistCollected};

/// Bumped when the serialized shape changes incompatibly; loaders reject
/// mismatches with [`PersistError::VersionMismatch`]. Version 2 made
/// [`QueryKey::to_path`] injective by escaping segments.
pub const PERSIST_VERSION: u32 = 2;

#[derive(Debug, Error)]
pub enum PersistError {
    #[error("persistence io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("persistence serialize error: {0}")]
    Serialize(#[from] serde_json::Error),
    /// Surfaced by persisters that decline to tolerate a parse failure; core
    /// itself never constructs this variant.
    #[error("persistence deserialize error: {0}")]
    Deserialize(String),
    #[error("persistence version mismatch: expected {expected}, found {found}")]
    VersionMismatch { expected: u32, found: u32 },
    #[error("persistence bad path: {0}")]
    BadPath(String),
    /// A required resource could not be acquired (e.g. a file lock).
    #[error("persistence permission denied: {0}")]
    Permission(String),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PersistedEntry {
    /// Opaque to core; typed round-trips go through the registries.
    pub value: JsonValue,
    /// Wall-clock ms since the UNIX epoch when the entry was cached.
    pub cached_at: u64,
    /// The cache policy in force when the entry was cached.
    pub cache_policy: CachePolicy,
    /// Opaque metadata captured from `Fetched::meta` (e.g. HTTP ETags),
    /// read by the `gpui-query-http` crate.
    pub meta: Option<JsonValue>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PersistSnapshot {
    /// Keyed by [`QueryKey`] path string so the snapshot is serializable.
    pub entries: HashMap<String, PersistedEntry>,
    /// See [`PERSIST_VERSION`].
    pub version: u32,
}

impl PersistSnapshot {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            version: PERSIST_VERSION,
        }
    }
}

/// Owned counterpart to [`QueryKeyFilter`](crate::core::QueryKeyFilter), so a
/// filter can be pinned inside [`PersistOptions`] and other long-lived values.
#[derive(Clone, Debug)]
pub enum PersistFilter {
    Exact(QueryKey),
    Prefix(QueryKey),
    All,
}

impl PersistFilter {
    pub fn matches(&self, key: &QueryKey) -> bool {
        match self {
            PersistFilter::Exact(target) => key == target,
            PersistFilter::Prefix(prefix) => key.starts_with(prefix),
            PersistFilter::All => true,
        }
    }
}

/// Defaults: every entry, max age 24 hours, 500 ms debounce.
#[derive(Clone, Debug)]
pub struct PersistOptions {
    pub filter: PersistFilter,
    /// Entries older than this are skipped at save time; zero disables the
    /// check.
    pub max_age: Duration,
    /// Coalesces bursts of [`CacheMutation`](super::CacheMutation) into one
    /// save per window; [`Duration::ZERO`] skips the delay entirely.
    pub debounce: Duration,
}

impl Default for PersistOptions {
    fn default() -> Self {
        Self {
            filter: PersistFilter::All,
            max_age: Duration::from_secs(24 * 60 * 60),
            debounce: Duration::from_millis(500),
        }
    }
}

/// `None` means the downcast failed; the caller skips the entry.
type SerializeFn = Box<dyn Fn(&dyn std::any::Any) -> Option<JsonValue> + Send + Sync>;

/// Keyed on `T` alone (matching the bucket lookup): registering the same `T`
/// under two error types overwrites, and the surviving closure applies to
/// every `(T, E)` bucket.
#[derive(Default)]
pub struct SerializerRegistry {
    serializers: HashMap<TypeId, SerializeFn>,
}

impl SerializerRegistry {
    pub fn register<T: 'static>(&mut self, f: fn(&T) -> JsonValue) {
        let wrap = move |any: &dyn std::any::Any| -> Option<JsonValue> {
            // Unreachable (lookup is by TypeId::of::<T>()); degrade instead of panicking.
            any.downcast_ref::<T>().map(f)
        };
        self.serializers.insert(TypeId::of::<T>(), Box::new(wrap));
    }

    pub(crate) fn get(&self, type_id: TypeId) -> Option<&SerializeFn> {
        self.serializers.get(&type_id)
    }

    pub fn contains(&self, type_id: TypeId) -> bool {
        self.serializers.contains_key(&type_id)
    }
}

type HydrateStep =
    Arc<dyn Fn(&mut QueryClient, &QueryKey, &PersistedEntry, &mut App) -> bool + Send + Sync>;

/// Hydrate steps consumed by [`hydrate`]; a step returns `true` when it
/// decoded the value.
#[derive(Default)]
pub struct DeserializerRegistry {
    steps: Vec<HydrateStep>,
}

impl DeserializerRegistry {
    /// `None` from `deserialize` skips the entry; `Some(t)` ends the search
    /// for this entry, priming the value with its timestamp, policy, and
    /// meta unless the live resource is loading or already holds data.
    pub fn register<T, E>(&mut self, deserialize: fn(&JsonValue) -> Option<T>)
    where
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    {
        let step = move |client: &mut QueryClient,
                         key: &QueryKey,
                         entry: &PersistedEntry,
                         cx: &mut App|
              -> bool {
            let Some(t) = deserialize(&entry.value) else {
                return false;
            };
            client.hydrate_query_data::<T, E>(key.clone(), t, entry, cx);
            true
        };
        self.steps.push(Arc::new(step));
    }

    fn iter(&self) -> impl Iterator<Item = &HydrateStep> {
        self.steps.iter()
    }
}

/// Async persistence backend for [`QueryClient::persist_with`]. Not
/// object-safe (methods return `impl Future`): the driver monomorphizes over
/// the concrete `P`, and saves run on GPUI's background executor. See the
/// `gpui-query-persist` satellite crate for a reference disk implementation.
pub trait Persister: Send + Sync + 'static {
    /// Implementations should tolerate a missing or corrupt store by yielding
    /// an empty snapshot.
    fn load(&self) -> impl Future<Output = Result<PersistSnapshot, PersistError>> + Send;

    /// Replaces any previously stored data.
    fn save(
        &self,
        snapshot: &PersistSnapshot,
    ) -> impl Future<Output = Result<(), PersistError>> + Send;
}

/// Drop guard for [`QueryClient::persist_with`]: dropping it stops new saves,
/// but an already-armed task still collects and completes its final save.
pub struct PersistHandle {
    _subscription: Option<Subscription>,
}

impl PersistHandle {
    /// Observes nothing; for tests and no-op setups.
    pub fn empty() -> Self {
        Self {
            _subscription: None,
        }
    }
}

impl QueryClient {
    /// Registration is keyed by `T` alone, so registering `T` again
    /// overwrites the prior registration for `T`.
    pub fn register_serializer<T, E>(&mut self, f: fn(&T) -> JsonValue)
    where
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    {
        let registry = self
            .serializers
            .get_or_insert_with(SerializerRegistry::default);
        registry.register::<T>(f);
    }

    /// [`hydrate`] offers every on-disk entry to every registered
    /// deserializer (there is no type discriminator on [`PersistedEntry`]):
    /// one that accepts a JSON shape that is not its own `T` primes a foreign
    /// value into a bucket it does not belong to.
    pub fn register_deserializer<T, E>(&mut self, deserialize: fn(&JsonValue) -> Option<T>)
    where
        T: Clone + Send + Sync + 'static,
        E: Clone + Send + Sync + 'static,
    {
        let registry = self
            .deserializers
            .get_or_insert_with(DeserializerRegistry::default);
        registry.register::<T, E>(deserialize);
    }

    /// Only `Success` resources with a registered serializer are included.
    pub fn collect_persist_snapshot(
        &self,
        filter: &PersistFilter,
        max_age: Duration,
        cx: &App,
    ) -> PersistSnapshot {
        let out = self.collect_persist_delta(filter, max_age, &AHashMap::new(), cx);
        let mut snapshot = PersistSnapshot::new();
        snapshot.entries = out
            .fresh
            .into_iter()
            .map(|collected| (collected.key.to_path(), collected.entry))
            .collect();
        snapshot
    }

    /// One walk over the buckets: live entries whose data epoch differs from
    /// `flushed` are serialized, already-flushed ones come back as reused
    /// keys; the caller merges fresh and reused entries over its store.
    pub(crate) fn collect_persist_delta(
        &self,
        filter: &PersistFilter,
        max_age: Duration,
        flushed: &AHashMap<QueryKey, FlushIdentity>,
        cx: &App,
    ) -> PersistCollectOut {
        let Some(ref registry) = self.serializers else {
            return PersistCollectOut::default();
        };
        let now_ms = crate::client::time::current_time_ms();
        let max_age_ms = u64::try_from(max_age.as_millis()).unwrap_or(u64::MAX);
        let collect = crate::client::bucket::shared::PersistCollect::new(
            registry, filter, now_ms, max_age_ms, flushed,
        );

        let mut out = PersistCollectOut::default();
        out.reused.reserve(flushed.len());
        for bucket in self.buckets.values() {
            bucket.collect_persistable_into(cx, &collect, &mut out);
        }
        for bucket in self.infinite_buckets.values() {
            bucket.collect_persistable_into(cx, &collect, &mut out);
        }

        if let Some(meta_map) = &self.persisted_meta {
            for collected in &mut out.fresh {
                if let Some(m) = meta_map.get(&collected.key) {
                    collected.entry.meta = Some(m.clone());
                }
            }
        }
        out
    }

    /// Debounced [`Persister`] driver on the [`CacheMutation`](super::CacheMutation)
    /// dirty signal: collection happens at drain time, so a burst of bumps
    /// coalesces into one save of the latest state.
    ///
    /// Saves carry the full accumulated store, but only dirty entries (data
    /// epoch changed since the last flush) are re-serialized; entries
    /// removed from the cache are pruned. A flush with no dirty entries and
    /// no prunes does not save at all. Saves run one at a time: a flush
    /// landing while a save is in flight queues a follow-up flush, so
    /// snapshots reach the persister in flush order. A failed save restores
    /// the pre-flush state and retries with backoff, waiting at most 60
    /// seconds between attempts, until the save succeeds or the client goes
    /// away. A mutation landing during a failed save or during that wait
    /// makes the retry run immediately instead of waiting out the backoff.
    pub fn persist_with<P: Persister>(
        &self,
        persister: P,
        opts: PersistOptions,
        cx: &mut App,
    ) -> PersistHandle {
        let driver = FlushDriver {
            persister: Arc::new(persister),
            debounce: opts.debounce,
            bg: cx.background_executor().clone(),
            armed: Arc::new(AtomicBool::new(false)),
            flush_state: Arc::new(Mutex::new(PersistFlushState::new())),
            filter: opts.filter,
            max_age: opts.max_age,
        };

        let _ = cx.default_global::<super::CacheMutation>();

        let subscription = cx.observe_global::<super::CacheMutation>(move |cx| {
            if queue_flush(&driver.flush_state) {
                return;
            }
            if driver.armed.swap(true, Ordering::AcqRel) {
                return;
            }
            let driver = driver.clone();
            cx.spawn(async move |cx| driver.run(cx).await).detach();
        });

        PersistHandle {
            _subscription: Some(subscription),
        }
    }
}

struct FlushDriver<P> {
    persister: Arc<P>,
    filter: PersistFilter,
    max_age: Duration,
    debounce: Duration,
    bg: gpui::BackgroundExecutor,
    armed: Arc<AtomicBool>,
    flush_state: Arc<Mutex<PersistFlushState>>,
}

impl<P> Clone for FlushDriver<P> {
    fn clone(&self) -> Self {
        Self {
            persister: self.persister.clone(),
            filter: self.filter.clone(),
            max_age: self.max_age,
            debounce: self.debounce,
            bg: self.bg.clone(),
            armed: self.armed.clone(),
            flush_state: self.flush_state.clone(),
        }
    }
}

enum FlushStep {
    Again,
    Done,
}

enum Staged {
    Recollect,
    Unchanged,
    Save {
        snapshot: Arc<PersistSnapshot>,
        undo: FlushUndo,
    },
}

impl<P: Persister> FlushDriver<P> {
    async fn run(self, cx: &mut gpui::AsyncApp) {
        if !self.debounce.is_zero() {
            self.bg.timer(self.debounce).await;
        }
        self.armed.store(false, Ordering::Release);
        let mut ownership: Option<FlushOwnership> = None;
        while let FlushStep::Again = self.flush_once(&mut ownership, cx).await {}
        drop(ownership.take());
    }

    async fn flush_once(
        &self,
        ownership: &mut Option<FlushOwnership>,
        cx: &mut gpui::AsyncApp,
    ) -> FlushStep {
        if !cx.has_global::<QueryClient>() {
            return FlushStep::Done;
        }
        let Some(flushed_snapshot) = self.claim_save_or_queue(ownership) else {
            return FlushStep::Done;
        };
        let delta = cx.update_global::<QueryClient, _>(|client, cx| {
            Some(client.collect_persist_delta(&self.filter, self.max_age, &flushed_snapshot, cx))
        });
        let Some(delta) = delta else {
            return FlushStep::Done;
        };
        drop(flushed_snapshot);
        match self.stage(delta) {
            Staged::Recollect => FlushStep::Again,
            Staged::Unchanged => FlushStep::Done,
            Staged::Save { snapshot, undo } => self.save(snapshot, undo, cx).await,
        }
    }

    fn claim_save_or_queue(
        &self,
        ownership: &mut Option<FlushOwnership>,
    ) -> Option<Arc<AHashMap<QueryKey, FlushIdentity>>> {
        let mut state = lock_flush_state(&self.flush_state);
        if ownership.is_none() && state.save_in_flight {
            state.save_queued = true;
            let waker = state.retry_waker.take();
            drop(state);
            if let Some(waker) = waker {
                waker.wake();
            }
            return None;
        }
        if ownership.is_none() {
            let token = state.take_ownership();
            *ownership = Some(FlushOwnership {
                flush_state: self.flush_state.clone(),
                token,
            });
        }
        Some(Arc::clone(&state.flushed))
    }

    fn stage(&self, delta: PersistCollectOut) -> Staged {
        let mut state = lock_flush_state(&self.flush_state);
        let pruned = state.pruned_keys(&delta);
        if delta.fresh.is_empty() && pruned.is_empty() {
            state.consecutive_failures = 0;
            return if state.take_queued_flush_or_release() {
                Staged::Recollect
            } else {
                Staged::Unchanged
            };
        }
        let undo = state.apply(pruned, delta.fresh);
        Staged::Save {
            snapshot: state.store.clone(),
            undo,
        }
    }

    async fn save(
        &self,
        snapshot: Arc<PersistSnapshot>,
        undo: FlushUndo,
        cx: &mut gpui::AsyncApp,
    ) -> FlushStep {
        let persister = self.persister.clone();
        let result = self
            .bg
            .spawn(async move { persister.save(&snapshot).await })
            .await;
        match result {
            Ok(()) => {
                let queued = {
                    let mut state = lock_flush_state(&self.flush_state);
                    state.consecutive_failures = 0;
                    state.take_queued_flush_or_release()
                };
                if queued {
                    FlushStep::Again
                } else {
                    FlushStep::Done
                }
            }
            Err(err) => {
                eprintln!("persist_with: save failed: {}", save_failure_log_text(&err));
                self.recover(undo, cx).await
            }
        }
    }

    async fn recover(&self, undo: FlushUndo, cx: &mut gpui::AsyncApp) -> FlushStep {
        let (failures, queued) = {
            let mut state = lock_flush_state(&self.flush_state);
            state.roll_back(undo);
            state.consecutive_failures = state.consecutive_failures.saturating_add(1);
            let queued = state.save_queued;
            if queued {
                state.save_queued = false;
            }
            (state.consecutive_failures, queued)
        };
        if queued {
            return FlushStep::Again;
        }
        if !cx.has_global::<QueryClient>() {
            return FlushStep::Done;
        }
        wait_for_retry(
            self.flush_state.clone(),
            self.bg.clone(),
            backoff_delay(failures),
        )
        .await;
        {
            let mut state = lock_flush_state(&self.flush_state);
            state.save_queued = false;
            state.retry_waker = None;
        }
        FlushStep::Again
    }
}

/// Per-driver flush state: owning entity id + data epoch per key, plus the
/// full store as of the last save. The mutex guards the save handoff and the
/// in-flight/queued pair that orders saves; collection runs without it held.
struct PersistFlushState {
    flushed: Arc<AHashMap<QueryKey, FlushIdentity>>,
    store: Arc<PersistSnapshot>,
    save_in_flight: bool,
    save_queued: bool,
    consecutive_failures: u32,
    retry_waker: Option<Waker>,
    owner_token: u64,
    next_owner_token: u64,
}

/// What each key held before a flush touched it.
type FlushUndo = Vec<ReplacedEntry>;

struct ReplacedEntry {
    key: QueryKey,
    entry: Option<PersistedEntry>,
    identity: Option<FlushIdentity>,
}

impl PersistFlushState {
    fn new() -> Self {
        Self {
            flushed: Arc::new(AHashMap::new()),
            store: Arc::new(PersistSnapshot::new()),
            save_in_flight: false,
            save_queued: false,
            consecutive_failures: 0,
            retry_waker: None,
            owner_token: 0,
            next_owner_token: 0,
        }
    }

    fn take_ownership(&mut self) -> u64 {
        self.next_owner_token = self.next_owner_token.wrapping_add(1);
        if self.next_owner_token == 0 {
            self.next_owner_token = 1;
        }
        self.owner_token = self.next_owner_token;
        self.save_in_flight = true;
        self.owner_token
    }

    fn take_queued_flush_or_release(&mut self) -> bool {
        if self.save_queued {
            self.save_queued = false;
            true
        } else {
            self.save_in_flight = false;
            self.owner_token = 0;
            false
        }
    }

    fn pruned_keys(&self, delta: &PersistCollectOut) -> Vec<QueryKey> {
        // An entity lives under one key, so matching ids never count a key twice.
        let still_owned = delta.fresh.iter().filter(|collected| {
            self.flushed
                .get(&collected.key)
                .is_some_and(|(entity_id, _)| *entity_id == collected.identity.0)
        });
        if delta.reused.len() + still_owned.count() == self.flushed.len() {
            return Vec::new();
        }
        let live: AHashSet<&QueryKey> = delta
            .fresh
            .iter()
            .map(|collected| &collected.key)
            .chain(&delta.reused)
            .collect();
        self.flushed
            .keys()
            .filter(|key| !live.contains(key))
            .cloned()
            .collect()
    }

    fn apply(&mut self, pruned: Vec<QueryKey>, fresh: Vec<PersistCollected>) -> FlushUndo {
        let store = &mut Arc::make_mut(&mut self.store).entries;
        let flushed = Arc::make_mut(&mut self.flushed);
        let mut undo = FlushUndo::with_capacity(pruned.len() + fresh.len());
        for key in pruned {
            undo.push(ReplacedEntry {
                entry: store.remove(&key.to_path()),
                identity: flushed.remove(&key),
                key,
            });
        }
        for PersistCollected {
            key,
            identity,
            entry,
        } in fresh
        {
            undo.push(ReplacedEntry {
                entry: store.insert(key.to_path(), entry),
                identity: flushed.insert(key.clone(), identity),
                key,
            });
        }
        undo
    }

    /// Newest change first: one flush can write the same key twice.
    fn roll_back(&mut self, undo: FlushUndo) {
        let store = &mut Arc::make_mut(&mut self.store).entries;
        let flushed = Arc::make_mut(&mut self.flushed);
        for replaced in undo.into_iter().rev() {
            let path = replaced.key.to_path();
            match replaced.entry {
                Some(entry) => store.insert(path, entry),
                None => store.remove(&path),
            };
            match replaced.identity {
                Some(identity) => flushed.insert(replaced.key, identity),
                None => flushed.remove(&replaced.key),
            };
        }
    }
}

struct FlushOwnership {
    flush_state: Arc<Mutex<PersistFlushState>>,
    token: u64,
}

impl Drop for FlushOwnership {
    fn drop(&mut self) {
        if self.token == 0 {
            return;
        }
        let mut state = lock_flush_state(&self.flush_state);
        if state.owner_token == self.token {
            state.owner_token = 0;
            state.save_in_flight = false;
            state.save_queued = false;
            state.retry_waker = None;
        }
    }
}

fn lock_flush_state(flush_state: &Mutex<PersistFlushState>) -> MutexGuard<'_, PersistFlushState> {
    flush_state.lock().unwrap_or_else(|err| {
        eprintln!(
            "persist_with: {}",
            sanitize_persist_text("flush state lock poisoned; recovering")
        );
        err.into_inner()
    })
}

fn queue_flush(flush_state: &Mutex<PersistFlushState>) -> bool {
    let waker = {
        let mut state = lock_flush_state(flush_state);
        if !state.save_in_flight {
            return false;
        }
        state.save_queued = true;
        state.retry_waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
    true
}

fn backoff_delay(consecutive_failures: u32) -> Duration {
    let shift = consecutive_failures.saturating_sub(1);
    if shift >= 6 {
        Duration::from_secs(60)
    } else {
        Duration::from_secs(1_u64 << shift)
    }
}

async fn wait_for_retry(
    flush_state: Arc<Mutex<PersistFlushState>>,
    bg: gpui::BackgroundExecutor,
    delay: Duration,
) {
    let mut timer = Box::pin(bg.timer(delay));
    std::future::poll_fn(move |cx| {
        {
            let mut state = lock_flush_state(&flush_state);
            if state.save_queued {
                state.retry_waker = None;
                return Poll::Ready(());
            }
            state.retry_waker = Some(cx.waker().clone());
        }
        match timer.as_mut().poll(cx) {
            Poll::Ready(()) => {
                let mut state = lock_flush_state(&flush_state);
                if state
                    .retry_waker
                    .as_ref()
                    .is_some_and(|waker| waker.will_wake(cx.waker()))
                {
                    state.retry_waker = None;
                }
                Poll::Ready(())
            }
            Poll::Pending => Poll::Pending,
        }
    })
    .await;
}
/// Persister errors can embed payload or path detail (custom `Deserialize`
/// strings, `Permission` text), so log output passes the shared redactor.
pub(crate) fn save_failure_log_text(err: &PersistError) -> String {
    crate::core::error::sanitize::sanitize_message(&err.to_string())
}

/// Redacts secrets, paths, and emails from text headed for a log line.
pub fn sanitize_persist_text(text: &str) -> String {
    crate::core::error::sanitize::sanitize_message(text)
}

/// Persists nothing; loads an empty snapshot.
pub struct NoopPersister;

impl Persister for NoopPersister {
    async fn load(&self) -> Result<PersistSnapshot, PersistError> {
        Ok(PersistSnapshot::new())
    }

    async fn save(&self, _snapshot: &PersistSnapshot) -> Result<(), PersistError> {
        Ok(())
    }
}

fn check_persist_version(snapshot: &PersistSnapshot) -> Result<(), PersistError> {
    if snapshot.version != PERSIST_VERSION {
        return Err(PersistError::VersionMismatch {
            expected: PERSIST_VERSION,
            found: snapshot.version,
        });
    }
    Ok(())
}

/// Load and version-check a snapshot without borrowing a
/// [`QueryClient`](super::QueryClient) or an [`App`], so the load can be
/// awaited or spawned on the background executor without holding a GPUI
/// global lease across the await. Apply the result with
/// [`hydrate_with_snapshot`].
pub async fn load_persisted<P: Persister>(persister: &P) -> Result<PersistSnapshot, PersistError> {
    let snapshot = persister.load().await?;
    check_persist_version(&snapshot)?;
    Ok(snapshot)
}

/// Apply an already loaded snapshot to the live cache synchronously.
/// Deserializers are read at apply time, so one registered while the load
/// was in flight is used. The persister's output is trusted beyond the
/// version check: one reading untrusted storage must validate payloads
/// itself.
pub fn hydrate_with_snapshot(
    client: &mut QueryClient,
    snapshot: &PersistSnapshot,
    filter: &PersistFilter,
    max_age: Duration,
    cx: &mut App,
) -> Result<(), PersistError> {
    check_persist_version(snapshot)?;
    let now_ms = crate::client::time::current_time_ms();
    let max_age_ms = u64::try_from(max_age.as_millis()).unwrap_or(u64::MAX);

    let Some(deserializers) = client.deserializers.as_ref() else {
        return Ok(());
    };

    let steps: Vec<HydrateStep> = deserializers.iter().cloned().collect();

    for (key_path, entry) in &snapshot.entries {
        let key = QueryKey::from_path(key_path);
        if !filter.matches(&key) {
            continue;
        }
        if max_age_ms > 0 && now_ms.saturating_sub(entry.cached_at) > max_age_ms {
            continue;
        }
        for step in &steps {
            if step(client, &key, entry, cx) {
                break;
            }
        }
    }

    Ok(())
}

/// Load a snapshot and re-prime the live cache with it. Stored `to_path()`
/// keys are decoded with `QueryKey::from_path` so `Exact`/`Prefix` filters
/// match live multi-segment keys. Returns the full loaded snapshot so
/// callers can inspect entries or prime types with no registered
/// deserializer.
///
/// Callers inside GPUI tasks should prefer [`load_persisted`] followed by
/// [`hydrate_with_snapshot`]: `load_persisted` borrows neither the client
/// nor the app, so it can run on the background executor without holding a
/// `QueryClient` lease across the await.
pub async fn hydrate<P: Persister>(
    client: &mut QueryClient,
    persister: &P,
    filter: &PersistFilter,
    max_age: Duration,
    cx: &mut App,
) -> Result<PersistSnapshot, PersistError> {
    let snapshot = load_persisted(persister).await?;
    hydrate_with_snapshot(client, &snapshot, filter, max_age, cx)?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_failure_log_text_redacts_hostile_detail_and_keeps_benign() {
        let hostile =
            PersistError::Permission("cache write denied for token= supersecretvalue".to_string());
        let logged = save_failure_log_text(&hostile);
        assert!(logged.contains("[REDACTED_TOKEN]"), "{logged}");
        assert!(!logged.contains("supersecretvalue"));

        let path = PersistError::BadPath("no cache dir for /home/alice/app".to_string());
        let logged = save_failure_log_text(&path);
        assert!(logged.contains("[REDACTED_PATH]"), "{logged}");
        assert!(!logged.contains("/home/alice/app"));

        let benign = PersistError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "cache file missing",
        ));
        assert_eq!(
            save_failure_log_text(&benign),
            benign.to_string(),
            "benign io diagnostics must pass through unredacted"
        );
    }

    #[test]
    fn sanitize_persist_text_redacts_paths_tokens_and_emails() {
        let hostile =
            "failed for alice@example.com at /home/alice/cache.json with token= supersecretvalue";
        let logged = sanitize_persist_text(hostile);
        assert!(logged.contains("[REDACTED_EMAIL]"), "{logged}");
        assert!(logged.contains("[REDACTED_PATH]"), "{logged}");
        assert!(logged.contains("[REDACTED_TOKEN]"), "{logged}");
        assert!(!logged.contains("alice@example.com"), "{logged}");
        assert!(!logged.contains("/home/alice/cache.json"), "{logged}");
        assert!(!logged.contains("supersecretvalue"), "{logged}");
        assert_eq!(
            sanitize_persist_text("cache file missing"),
            "cache file missing"
        );
    }
}
