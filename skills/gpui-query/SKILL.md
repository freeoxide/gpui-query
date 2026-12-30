---
name: gpui-query
description: "Use when building a GPUI app that depends on gpui-query (v0.3.1): writing use_query / use_mutation / use_infinite_query / use_query_select hooks; configuring in-memory CachePolicy (NoCache/Ttl/StaleWhileRevalidate) or RetryPolicy; constructing QueryKey / QueryKeyFilter; calling QueryClient for fetch_query / prefetch / set_query_data / invalidate_queries / cancel_queries / reset_queries / remove_queries; wiring cx.set_global(QueryClient::new()); or debugging observer re-render / stale-write / GC behavior. Do NOT use for general GPUI app work that does not involve gpui-query, for the HTTP-cache/disk-persistence satellites (use the gpui-query-extensions skill), or for editing the gpui-query crate itself (see AGENTS.md for crate-internal work)."
---

# gpui-query (essential)

Async state management for [GPUI](https://github.com/zed-industries/gpui), inspired by TanStack Query v5. You write a fetcher; the library caches, retries, deduplicates, invalidates, garbage-collects, and cooperatively cancels. Crate: `gpui-query` v0.3.1. This skill covers the in-memory core/client/hook tiers (persistence and HTTP-cache satellites are separate).

## Install

Three strictly-additive tiers, glob re-exported at the crate root (`pub use core::*; pub use client::*; pub use hook::*;`); import everything from `gpui_query::`.

| Tier | Cargo line | What you get |
|---|---|---|
| core only (no GPUI) | `gpui-query = { version = "0.3.1", default-features = false, features = ["core"] }` | `QueryResource` state machine, `CachePolicy`, `RetryPolicy`, `QueryKey`, `QuerySignal`. Zero GPUI dep, usable in non-GPUI libs. |
| client (DEFAULT) | `gpui-query = "0.3.1"` | + `QueryClient` GPUI `Global`: type-partitioned buckets, GC, bulk invalidate/cancel/reset/remove, observers, `PreparedFetch`. |
| hooks | `gpui-query = { version = "0.3.1", features = ["hook"] }` | + `use_query` / `use_mutation` / `use_infinite_query` / `use_query_select`. |

Versions up to 0.3.1 build against gpui 0.2.2, where an app starts with `Application::new().run(...)`. Later versions pull `gpui = "0.3.0"`: startup goes through `gpui_platform::application()` (gpui 0.3 removed `Application::new()`), and async context calls return plain values instead of `Result`. On macOS, `gpui_platform` needs the Metal Toolchain (`xcodebuild -downloadComponent MetalToolchain`) unless its `runtime_shaders` feature is on. Core-only builds need neither.

## Mental model

**Two-phase fetch lifecycle.** Every fetch is gated by a monotonic `RequestId` minted per-resource by a `RequestSequencer` co-located in the bucket. The lifecycle:

1. `begin_request` → `QueryBeginResult` (`Started { request_id, .. }` | `CacheHit` | `StaleCacheHit { request_id, .. }` | `IgnoredWhileLoading`). Transitions status to `LoadingEmpty`/`LoadingWithData` and installs a fresh `QuerySignal`.
2. Caller fetches async (cooperative: poll `signal.is_cancelled()` to abort early).
3. `accept_current_request(request_id) -> Option<RequestGuard>`: `Some` ONLY if `request_id` is still the active one. A superseded fetch gets `None`.
4. `complete_success(guard, data, now_ms)` / `complete_failure(guard, error, now_ms)` consume the single-use `RequestGuard` by value.

**`RequestGuard` is the authoritative stale-write protection.** A cancelled or superseded async task can `accept` → `None` and its result is silently discarded. Do NOT rely on a `signal.is_cancelled()` check after the fetch returns (the TOCTOU window); the guard is what guarantees correctness. The hooks wrap all of this for you; you only complete a fetch yourself through `PreparedFetch` or a manual resource.

**Status states** (`QueryStatus`, `#[derive(Default)]` so `Idle` is the start):

```
Idle → LoadingEmpty → Success | Failure
Success → LoadingWithData → Success | Failure   (refetch)
```

- `is_loading()` = `LoadingEmpty | LoadingWithData`
- `is_pending()` = `Idle | LoadingEmpty` (TanStack `isPending` parity)
- Plus `Cancelled` (explicit cancel).

Plain-query fetch tasks are `.detach()`ed: the signal and guard already prevent stale writes. Infinite queries and mutations store the task on the resource, so a replacement call hard-aborts the prior one. A query fetch survives a component unmount and lands in the cache; a mutation is aborted when its last handle drops.

## Quick start

```rust
use gpui_query::{use_query, QueryClient};

// Once, at app startup. Without it, every construction hook logs a warning in debug
// builds and falls back to a standalone entity (no shared cache, no GC, no
// bulk ops), in every build mode, and never panics for a missing client.
// Always set it.
cx.set_global(QueryClient::new());

struct UserList {
    users: gpui::Entity<gpui_query::QueryResource<Vec<User>, MyError>>,
    _subscription: gpui::Subscription,   // store both; see Observers
}

impl UserList {
    fn new(cx: &mut gpui::Context<Self>) -> Self {
        let (users, sub) = use_query(
            "users",                              // &str: Into<QueryOptions>
            |signal| async move {
                if signal.is_cancelled() { return Err(MyError::Cancelled); }
                Ok(fetch_users().await?)
            },
            cx,
        );
        Self { users, _subscription: sub }
    }
}
```

Every hook returns `(Entity<Resource>, Subscription)`; both must be stored. Dropping the `Subscription` kills the observation and the component stops re-rendering on state changes.

## use_query / use_query_with_policy

```rust
pub fn use_query<T, E, C, F, Fut>(
    options: impl Into<QueryOptions>,
    fetcher: F,
    cx: &mut Context<C>,
) -> (Entity<QueryResource<T, E>>, Subscription)
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    C: 'static,
    F: Fn(QuerySignal) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static;
```

`use_query_with_policy` is identical except `Fut: Future<Output = Result<Fetched<T>, E>>`: the fetcher returns a `Fetched<T>` so a server-derived `CachePolicy` overrides the resource's policy on success (**"server wins"**):

```rust
use gpui_query::{use_query_with_policy, QueryOptions, Fetched, CachePolicy};

let (entity, _sub) = use_query_with_policy(
    QueryOptions::new("user/42"),
    |signal| async move {
        let (user, cc) = fetch_user_with_cache_control().await?;
        // Fetched::with_policy overrides the resource's policy with the
        // server's (e.g. parsed from Cache-Control). Fetched::new(user)
        // keeps the caller's policy unchanged.
        Ok(Fetched::with_policy(user, cc))
    },
    cx,
);
```

`Fetched::new(data)` keeps the caller's policy; `Fetched::with_policy(data, policy)` replaces it after `complete_success`, so subsequent freshness/SWR checks use the server's TTL.

`QueryOptions` builder (also `From<&str>` / `From<String>` / `From<QueryKey>` / `From<(QueryKey, CachePolicy, RequestPolicy)>`):

| Builder | Effect |
|---|---|
| `.cache_policy(p)` | Per-query cache policy (default `Ttl { ttl_ms: 60_000 }`). |
| `.request_policy(p)` | `LatestWins` (default) or `IgnoreWhileLoading`. |
| `.retry_policy(p)` | Per-query retry (default 3 + exponential). Installed onto the entity; without a hook the resource starts at `RetryPolicy::no_retries()`. |
| `.force()` | `force_fetch = true`: bypass cache freshness on the mount fetch and override `refetch_on_mount: Never`. |
| `.gc_time(ms)` | Reserved, no effect today (GC runs off `QueryClient::with_gc_time`). |
| `.keep_previous()` | Deprecated, never had an effect. A refetch already keeps the previous data. |
| `refetch_on_mount` field | `Never` skips the mount fetch unless `force()` is set. `IfStale` and the default `Always` fetch on mount when not already loading: a fresh `Success` short-circuits, while `Idle`, stale or expired `Success`, and `Failure` refetch. |
| `refetch_on_window_focus` / `refetch_on_reconnect` fields | Deprecated, never had an effect. Window-focus and reconnect refetching are not implemented. |

**Imperative refetch** on an existing entity (button click, timer; a no-op while the data is fresh, so call `invalidate_queries` first to force it): `fetch_query(&entity, || async { ... }, cx)`. Variants: `fetch_query_with_policy` (server-wins) and `fetch_query_with_signal` (`FnOnce(QuerySignal) -> Fut`; **no retries** because `FnOnce` is consumed on first call).

## use_mutation

```rust
pub fn use_mutation<V, T, E, C>(
    options: impl Into<MutationOptions>,          // use_mutation((), cx) works via From<()>
    cx: &mut Context<C>,
) -> (Entity<MutationResource<V, T, E>>, Subscription)
where V: Clone + Send + Sync + 'static, T: Clone + Send + Sync + 'static,
      E: Clone + Send + Sync + 'static, C: 'static;
```

`MutationResource<V, T, E>`: `V` = variables (input), `T` = success output, `E` = error (defaults to `QueryError`). Status: `Idle` → `Loading` → `Success` | `Failure`.

Trigger with `mutate` (or `mutate_with_callbacks`):

```rust
pub fn mutate<V, T, E, C, F, Fut>(
    entity: &Entity<MutationResource<V, T, E>>,
    variables: V,
    mutator: F,                                  // Fn(V) -> Fut
    cx: &mut Context<C>,
) where ...;

pub fn mutate_with_callbacks<V, T, E, C, F, Fut>(
    entity: &Entity<MutationResource<V, T, E>>,
    variables: V,
    mutator: F,
    callbacks: MutationCallbacks<T, E>,
    cx: &mut Context<C>,
);
```

`MutationCallbacks::new().on_success(|t: &T| ...).on_error(|e: &E| ...).on_settled(|opt_t: Option<&T>, opt_e: Option<&E>| ...)`. The closures are `Fn(&T)` / `Fn(&E)` / `Fn(Option<&T>, Option<&E>)` (borrowed, not owned); they fire on the terminal outcome (after retries exhaust / first success), and get no `cx`, so they cannot update entities or the client. To invalidate queries on success, `cx.observe` the mutation entity and check for `MutationStatus::Success`.

```rust
use gpui_query::hook::{use_mutation, mutate_with_callbacks, MutationCallbacks};

// In handle_submit:
mutate_with_callbacks(
    &self.create_user,
    NewUser { name },
    |vars| async move { api_create_user(vars).await },
    MutationCallbacks::new()
        .on_success(|_user: &User| { /* navigate, etc. */ })
        .on_settled(|_, _| { /* always: hide spinner */ }),
    cx,
);
```

Behavior:
- **Concurrent guard:** `mutate` does an atomic check+`begin` inside one `entity.update`. If already `Loading`, the call is a no-op (no second in-flight mutation on the same entity).
- **Drop:** dropping the entity aborts the mutation, so do not rely on a callback then. `reset()` mid-mutation fires `on_settled(None, None)`.
- **Hard-abort:** the task is stored via `set_current_task`; a replacement `mutate` or component unmount aborts the prior task.
- `mutate_by_ref` / `mutate_arc`: mutator takes `&V` (borrowed from a stored `Arc<V>`), so the retry loop does **no `V::clone` per attempt**. `V: Clone` is still required (the initial `begin` stores one owned copy).
- `use_mutation_state::<V,T,E,_>(cx)` returns all registered mutation entities of that type triple (for devtools / batch views).

**Optimistic update pattern**: write to the cache before the mutation resolves, then invalidate/refetch on settle:

```rust
// Before mutate: add the user to the cached list so the UI updates instantly.
cx.update_global::<gpui_query::QueryClient, _>(|c, cx| {
    let mut users = c.get_query_data::<Vec<User>, MyError>(&"users".into(), cx).unwrap_or_default();
    users.push(User { name: name.clone(), ..Default::default() });
    c.set_query_data::<Vec<User>, MyError>("users", users, cx);
});
// On settle, in a cx.observe on the mutation entity: invalidate_queries, then
// fetch_query if the list is on screen.
```

`set_query_data` saves the previous data and resets the query to the client's default policies until the hook mounts again; the resource exposes `rollback_to_previous()` if you need to undo on failure.

## use_infinite_query

```rust
pub fn use_infinite_query<T, E, C, FNext, Fut>(
    options: InfiniteQueryOptions,               // concrete (not impl Into)
    fetch_next: FNext,
    cx: &mut Context<C>,
) -> (Entity<InfiniteQueryResource<T, E>>, Subscription)
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    C: 'static,
    FNext: Fn(Option<&T>) -> Fut + 'static,      // receives the last page (or None)
    Fut: Future<Output = Result<(T, bool), E>> + Send + 'static;  // (page, has_more)
```

The fetcher returns `(page_data, has_more)`. `Option<&T>` is the previously-loaded last page so the fetcher can derive a cursor. Drive pagination imperatively:

```rust
use gpui_query::{use_infinite_query, fetch_next_page_infinite, InfiniteQueryOptions};

let (feed, _sub) = use_infinite_query(
    InfiniteQueryOptions::new("feed").max_pages(20),
    |last: Option<&Vec<Post>>| {
        // Read the cursor before `async move`: the future cannot borrow the page.
        let cursor = last.and_then(|p| p.last().map(|x| x.id)).unwrap_or(0);
        async move {
            let (posts, more) = fetch_page(cursor).await?;
            Ok::<_, MyError>((posts, more))
        }
    },
    cx,
);

// On scroll-to-bottom:
fetch_next_page_infinite(&self.feed, |last| { /* same shape */ }, cx);
// Backward: fetch_previous_page_infinite(&entity, |first| { ... }, cx);
```

`InfiniteQueryOptions`: `.max_pages(n)` (default `Some(50)`, bounded to prevent unbounded growth), `.unbounded_pages()` (`None`, never evict; use with caution), plus `.cache_policy()` / `.retry_policy()` / `.gc_time()` builders (`.gc_time()` is reserved; GC runs off `QueryClient::with_gc_time`). Construct via `InfiniteQueryOptions::new(key)` or `InfiniteQueryOptions::from("feed")`.

`InfiniteQueryResource<T, E>` accessors:

| Method | Returns |
|---|---|
| `pages()` | `&VecDeque<Arc<T>>`: all loaded pages, first→last. |
| `page_count()` / `has_data()` | page count / any loaded. |
| `first_page()` / `last_page()` | `Option<&T>` borrowed views. |
| `first_page_arc()` / `last_page_arc()` | `Option<Arc<T>>`: cheap refcount bump to hand to a fetcher. |
| `has_next_page()` / `has_previous_page()` | more pages available in either direction. |
| `is_fetching_next_page()` / `is_fetching_previous_page()` | a page fetch is in flight. |
| `is_page_data_valid()` | `true` on `Success`/`LoadingWithData`; on `Failure` returns `true` if pages exist (the failure is scoped to the last page fetch; prior pages stay valid). |

`FetchDirection` (set at construction, not by the hook options): `ForwardOnly` (default; `has_next_page` starts `true` as an assumption, fetcher's `has_more` drives it false) vs `Bidirectional` (both start `false`; use `InfiniteQueryResource::new_bidirectional`). The default hook uses `ForwardOnly`.

## use_query_select

Project cached data through a `SelectTransform<T, U>`: multiple derived views over one cache entry, no duplication.

```rust
pub type QuerySelectResult<T, U, E> = (
    Entity<MappedQueryResource<T, U, E>>,
    Entity<QueryResource<T, E>>,
    (Subscription, Subscription),            // query sub + mapped observer sub
);

pub fn use_query_select<T, U, E, C, F, Fut>(
    options: impl Into<QueryOptions>,
    transform: SelectTransform<T, U>,        // SelectTransform::new(|t: &T| -> U)
    fetcher: F,
    cx: &mut Context<C>,
) -> QuerySelectResult<T, U, E>
where T: Clone + PartialEq + Send + Sync + 'static, U: 'static, /* ... */;
```

```rust
use gpui_query::{use_query_select, QueryOptions, core::SelectTransform};

let count = SelectTransform::new(|users: &Vec<User>| users.len());
let (mapped, query_entity, subs) = use_query_select(
    QueryOptions::new("users"),
    count,
    |signal| async move { Ok(fetch_users().await?) },
    cx,
);
// mapped.read(cx).data()  -> Option<usize>
```

Store **both** subscriptions (`(query_sub, mapped_sub)`) or the projection stops updating. The transform closure runs on every `MappedQueryResource::data()` call (no output cache); for expensive transforms, bind `let data = mapped.read(cx).data();` once per render and reuse. The mapped entity re-syncs only when the source data was written since the last sync (a data epoch, not a `PartialEq` compare).

## CachePolicy

`#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]`. Default (via `QueryOptions` and `QueryClient`): `Ttl { ttl_ms: 60_000 }`.

| Variant | Behavior | Freshness |
|---|---|---|
| `NoCache` | Always fetch; never short-circuits. | `is_fresh` always false; `is_expired` always true. |
| `Ttl { ttl_ms }` | Serve fresh within TTL. | `is_fresh(age)` when `age <= ttl_ms` (**inclusive** boundary, opposite of HTTP `max-age`; mind the off-by-one). |
| `StaleWhileRevalidate { ttl_ms, stale_ms }` | `[0, ttl]` fresh; `[ttl, ttl+stale]` serve stale + background revalidate; past `ttl+stale` expired. | `is_stale_but_serveable(age)` in the stale window. |

Helper methods: `can_short_circuit()` (Ttl/SWR), `can_serve_stale()` (SWR only), `is_fresh(age)`, `is_stale_but_serveable(age)`, `is_expired(age)`, `ttl_ms()`, `total_valid_ms()` (Ttl → `ttl_ms`; SWR → `ttl_ms + stale_ms` saturating). `Ttl { ttl_ms: 0 }` is fresh only at age 0. `StaleWhileRevalidate { ttl_ms: 0, .. }` serves stale at once while it revalidates.

## RetryPolicy

All four fields public; builder pattern.

```rust
pub struct RetryPolicy {
    pub max_retries: u32,              // 0 = no retries
    pub retry_delay_ms: u64,           // base delay
    pub exponential_backoff: bool,
    pub max_retry_delay_ms: u64,       // configured cap
}
```

| Constructor / builder | Result |
|---|---|
| `RetryPolicy::no_retries()` | `max_retries: 0`. (A bare `QueryResource::new` starts here; the hook installs the real policy.) |
| `RetryPolicy::new(n)` | `max_retries: n`, base 1000ms, no exponential, cap 30_000ms. |
| `RetryPolicy::default()` | `new(3).with_exponential_backoff()`: **3 retries, exponential, 1s base, 30s cap.** |
| `.with_delay(ms)` / `.with_exponential_backoff()` / `.with_max_delay(ms)` | mutators. |

`delay_for_attempt(attempt)` (0-based):

- exponential off → constant `retry_delay_ms`.
- exponential on → `retry_delay_ms * 2^attempt`, where the shift is clamped to 62 (prevents overflow) and the multiply is saturating; then `.min(max_retry_delay_ms).min(3_600_000)`, a **hard 1-hour ceiling** regardless of config.

`should_retry(current_retries)` = `current_retries < max_retries`. The rest-state contract is uniform across families: `retry_count` is nonzero only mid-retry-sequence, 0 after an accepted success or terminal failure, and discards or a mutation `cancel()` never touch it. Mutations reach that state by resetting on `begin`; queries reset inside the accept guard on completion.

## QueryKey + QueryKeyFilter

`QueryKey`: hierarchical key backed by `Arc<[Arc<str>]>` (clone = one refcount bump regardless of length). Serde-flexible (deserializes from a JSON string array OR a bare string).

```rust
// Construction
QueryKey::from("users")                         // From<&str> -> single segment
QueryKey::from(["users", "42", "posts"])        // From<[&str; N]> -> multi-segment
QueryKey::from_single("users")
QueryKey::new(["users", &id.to_string()])       // PANICS on an empty iterator; guard emptiness
```

Accessors: `parts() -> &[Arc<str>]`, `as_single() -> Option<&str>` (only if exactly one segment), `first_segment() -> &str` (first segment only, NOT the joined key), `to_path() -> String` (`"::"`-joined, e.g. `"users::42::posts"`), `join(extra) -> QueryKey` (O(n) copy; prefer one `new([...])` over chained `.join()`). `starts_with(prefix)` is **segment-wise** (used by `Prefix` filters); an empty prefix matches every valid key.

`QueryKeyFilter<'a>` (used by every bulk op on `QueryClient`):

| Variant | Matches |
|---|---|
| `Exact(&QueryKey)` | only that exact key. |
| `Prefix(&QueryKey)` | all keys that `starts_with` it (segment-wise: `["users"]` matches `["users", "42", "posts"]`). |
| `All` | every key. |

## QueryClient API

A GPUI `Global`. Set once: `cx.set_global(QueryClient::new())`. Access from anywhere: `cx.global::<QueryClient>()` / `cx.update_global::<QueryClient, _>(|c, cx| ...)`.

**Construction:**
- `QueryClient::new()`: defaults (`Ttl 60s`, `LatestWins`, `gc_time_ms: 300_000`).
- `QueryClient::with_policies(cache, request)`: default policies for `resource()` and `prepare_fetch_query`. Hooks ignore them and read `QueryOptions`.
- `.with_gc_time(ms)`: how long an unused query stays cached (`Success` stays twice as long). Values `< 1000` are clamped to `1000`, except `0`, which drops a query with its last handle and turns automatic sweeps off. Set it before the client creates any query.

**Resource access** (type-partitioned by `(T, E)`):
```rust
client.resource::<Vec<User>, MyError>("users", cx)                  // get-or-create with default policies
client.resource_with_policies::<T, E>(key, cache, request, cx)      // explicit policies
client.query::<T, E>(&key)            // Option<Entity<QueryResource<T, E>>>
client.all_queries::<T, E>()          // Vec<Entity<...>>  (allocates)
```

**Data accessors** (ergonomic cache reads/writes; type params required):
```rust
client.get_query_data::<Vec<User>, MyError>(&QueryKey::from("users"), cx)           // Option<Vec<User>> (clones T)
client.with_query_data::<Vec<User>, MyError, _>(&QueryKey::from("users"), cx, |u: &Vec<User>| u.len())  // Option<R>, zero-clone
client.set_query_data::<Vec<User>, MyError>("users", data, cx)      // creates resource if absent; saves previous for rollback
```

**Bulk operations** (take `&QueryKeyFilter`, operate across all query + infinite buckets):
```rust
client.invalidate_queries(&filter, cx)   // clears last_updated_at; DATA RETAINED but now stale -> next mount or fetch_query refetches
client.reset_queries(&filter, cx)        // back to Idle, clears data/error
client.remove_queries(&filter)           // drops entries entirely (no cx needed)
client.cancel_queries(&filter, cx)       // cooperative-cancel in-flight (signal.cancel(); a late result is ignored)
```
`invalidate_queries` is the workhorse after a mutation: it marks matching keys stale so the next `use_query` mount or `fetch_query` refetches, without dropping the cached value (avoids a loading flash).

**GC and diagnostics:**
- Retention: a query stays cached after its last view closes, so a remount finds the data. `Success` and still-running loads stay for twice the GC time (`Success` longer while a stale-while-revalidate policy can serve it), `Idle`/`Failure`/`Cancelled` for the GC time, `NoCache` not at all. The time counts from the last fetch or mount, or the last sweep that found the query in use, not from the view closing. A query in use is never collected. An infinite list is reused only while fresh.
- `client.gc(cx)` / `gc_with_time(now_ms, cx)`: sweep now. The client also sweeps on a timer while it holds unused queries, and every 64 operations (at most once a second), so you rarely call it.
- Each `(T, E)` type has a soft cap of 10,000 queries; past that, the oldest unused ones are evicted first, and a running fetch never is.
- `client.diagnostics(cx) -> ClientDiagnostic`: per-resource key/status/cache-age for devtools.

**Imperative fetch / prefetch** (no observer attached; for warming the cache outside a component):
```rust
// fetchQuery: ignores the cache; returns None only if IgnoreWhileLoading meets a running fetch.
if let Some(p) = client.prepare_fetch_query::<UserData, MyError>("user/42", cx) {
    let signal = p.signal.clone();
    let entity = p.entity.clone();
    cx.spawn(async move |_, cx| {
        match fetch(signal).await {
            Ok(data) => cx.update(|cx| p.complete_success(data, cx)),   // no-op if superseded
            Err(e)   => cx.update(|cx| p.complete_failure(e, cx)),
        }
    }).detach();
}

// prefetchQuery: respects cache_policy; returns None on a fresh cache hit.
// The result stays cached for the GC window with no view mounted (not under NoCache).
if let Some(p) = client.prepare_prefetch_query::<T, E>(key, cache, request, cx) { /* ... */ }
```

`PreparedFetch<T, E>` is `#[must_use]`: it holds the entity, `request_id`, `signal`, and the captured `now_ms` (used as the logical completion time). `complete_success(data, cx)` / `complete_failure(err, cx)` consume it by value and are no-ops if the request was superseded.

### Manual `QueryResource` / `MutationResource` control

Beyond hooks, the entity itself exposes (call inside `entity.update(cx, |r, cx| …)`):

- `cancel(error: E) -> bool`: Loading → Cancelled, stashes current data into `previous_data`. **No-op (returns `false`) unless currently Loading.** `MutationResource::cancel(error: E)` returns nothing and ends in `Failure`.
- `reset()`: back to Idle; clears data / error / diagnostic counters, preserves policies and key.
- `set_data(data)` / `clear_data()`: optimistic primitives (write or clear without a fetch); `rollback_to_previous()` undoes a `set_query_data` / `set_data`.
- `is_data_stale()`: staleness heuristic; `complete_current_success(request_id, data, now_ms)` / `complete_current_failure(request_id, err, now_ms)` do accept + complete in one call for manual flows.

## Observers & re-render semantics

A single generic `Observer<R: ObservableResource>` with aliases `QueryObserver<T, E>`, `InfiniteQueryObserver<T, E>`, `MutationObserver<V, T, E>`. The hooks attach one automatically; manual use:

```rust
let sub = QueryObserver::new(&entity)
    .with_config(ObserverConfig { notify_on_status_change_only: true })  // default
    .observe(cx)?;   // Option<Subscription>: None if entity already dropped
```

**Re-renders fire only when `observable_status()` or the data changes.** `increment_retry()` / `prepare_retry()` (status stays `Loading`) and `set_current_task` do NOT re-render; this is why a 3-retry mutation doesn't paint 3 times. Set `notify_on_status_change_only: false` to re-render on every `cx.notify()` of the entity; retry ticks do not call it.

**Subscription retention is mandatory.** A hook's returned `Subscription` must outlive the component's interest; dropping it detaches the observer and the component stops reacting. `use_query_select` returns **two** subscriptions (query + mapped observer); store both, usually as a tuple field.

## Gotchas

- **Inclusive TTL boundary.** `is_fresh(age)` is `age <= ttl_ms` (not `<`), the opposite of HTTP `max-age`. A `Ttl { ttl_ms: 1000 }` is still fresh at exactly 1000ms. Watch for off-by-one when translating server `Cache-Control`.
- **Empty-key panic.** `QueryKey::new(iter::empty())` panics unconditionally in all build modes. Use `from_single` / `From<&str>` / guard the iterator at the call site.
- **`QueryClient` missing is a warning, not a panic.** With no global `QueryClient` set, `use_query_manual` (and the `use_query` family delegating to it) and `use_infinite_query` print an `eprintln!` warning in debug builds and fall back to a standalone entity in every build mode (no shared cache, no GC, no bulk ops); `use_mutation` also prints a debug warning and skips client registration, so `use_mutation_state` returns empty. No hook panics for a missing client. Always `cx.set_global(QueryClient::new())` at startup.
- **Subscription drop kills observation.** Every hook returns `(Entity, Subscription)`; `use_query_select` returns a 3-tuple with two subs. Bind them as struct fields (`_subscription`), not temporaries, or the component freezes after first render.
- **Unmounting mid-fetch.** The fetch keeps running and its result goes into the cache; the `QuerySignal` is not set. Under `NoCache` or `with_gc_time(0)` the query is dropped with its last handle and the result is silently discarded. Call `cancel_queries` if closing a view should stop the work.
- **`QueryResource::new` starts with `no_retries()`.** The `use_query` hook installs the real `RetryPolicy` from options; if you construct resources directly (or call `fetch_query` on a manually-made entity), set it yourself via `entity.update(cx, |r, _| r.set_retry_policy(p))`.
- **Mutations are not retained.** A mutation lives as long as a view holds it. GC unregisters one from `use_mutation_state` even while a view holds it: `Success` after twice the GC time, `Failure` and never-run `Idle` after the GC time. A later `mutate` does not register it again.
- **`mutate` is a no-op when Loading.** The check+`begin` is atomic inside one `entity.update`; a racing second call cannot slip through. If you need to replace an in-flight mutation, cancel or reset first.
- **`max_pages` default is bounded.** `InfiniteQueryOptions` defaults to `Some(50)`. `ForwardOnly` (default direction) starts `has_next_page = true` as an assumption; the fetcher's `has_more` is what flips it false.
- **`MappedQueryResource::data()` re-runs the transform every call.** No output cache. Bind the result to a local once per render.
- **`cancel_queries` is two-step per match.** It reads `is_loading()` before mutating so non-loading entries don't get spurious observer notifications.
- **macOS Metal Toolchain.** Any tier pulling `gpui` (`client`/`hook`/`persist`) fails to build without it. `xcodebuild -downloadComponent MetalToolchain` once. Core-only builds are unaffected.

## Pointers

- Docs site: https://gpui-query.freeoxide.com/docs/ (guides under `/docs/guides/`: `caching`, `retry`, `query-keys`, `select-pattern`, `error-handling`; API reference under `/docs/api/`).
- Public API surface: everything is glob re-exported at the crate root. The `core::`, `client::`, and `hook::` modules are also public if you need a fully-qualified path (e.g. `gpui_query::core::SelectTransform`, `gpui_query::client::PreparedFetch`).
- Type parameters are load-bearing: `QueryResource<T, E>`, `MutationResource<V, T, E>` (E defaults to `QueryError`), `InfiniteQueryResource<T, E>`. `(T, E)` is the bucket partition key: the same key under two different type pairs is two separate cache entries.
