---
title: Queries
lede: "use_query API reference for gpui-query: query keys, fetchers, cache and request policies, status handling, and reactive updates in GPUI components."
group: API Reference
order: 3
---

Queries are the core primitive. You define a key, a fetcher, and some options. The library handles caching, deduplication, retry, and reactive updates.

Every query produces an `Entity<QueryResource<T, E>>` that you read during render. Your component re-renders when the entity's status changes or its data is replaced; same-status bookkeeping such as a retry counter increment does not trigger a render.

## use_query

```rust
fn use_query<T, E, C, F, Fut>(
    options: impl Into<QueryOptions>,
    fetcher: F,
    cx: &mut Context<C>,
) -> (Entity<QueryResource<T, E>>, Subscription)
where
    F: Fn(QuerySignal) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static,
```

This is the primary hook. Call it in your component's constructor, not in `render`. It gets or creates a `QueryResource` entity from the global `QueryClient`, sets up an observer that re-renders your component on status changes and data writes, and spawns a mount fetch unless `refetch_on_mount` is `Never` (see `QueryOptions` below). A mount fetch starts only when the resource is not already loading, and the cache check still short-circuits a fresh `Success` unless `force()` is set.

The fetcher receives a `QuerySignal` for cooperative cancellation. Check `signal.is_cancelled()` periodically in long-running fetchers and abort early when possible.

Returns a tuple of `(Entity<QueryResource<T, E>>, Subscription)`. Store the entity to read state during render. Store the subscription to keep the observation alive. Drop the subscription and the observation stops.

```rust
use gpui::{Context, Entity, Subscription};
use gpui_query::{use_query, QueryResource};

struct UserList {
    users: Entity<QueryResource<Vec<User>, MyError>>,
    _sub: Subscription,
}

impl UserList {
    fn new(cx: &mut Context<Self>) -> Self {
        // Simple: just a string key
        let (users, _sub) = use_query("users", |_signal| get_json("/users"), cx);

        Self { users, _sub }
    }
}
```

`get_json` is your own function. GPUI does not run Tokio, and `reqwest` panics without it, so run the request on a Tokio runtime you keep:

```rust
use std::sync::LazyLock;

use serde::de::DeserializeOwned;
use tokio::runtime::Runtime;

static TOKIO: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().expect("tokio runtime"));

async fn get_json<T: DeserializeOwned + Send + 'static>(path: &str) -> Result<T, MyError> {
    let url = format!("https://api.example.com{path}");
    let request = async move { reqwest::get(url).await?.json::<T>().await };
    Ok(TOKIO.spawn(request).await??)
}
```

`MyError` converts from `reqwest::Error` and `tokio::task::JoinError`. The samples on this page reuse both names.

With options:

```rust
use gpui_query::{CachePolicy, QueryOptions, RetryPolicy};

let (users, _sub) = use_query(
    QueryOptions::new("users")
        .cache_policy(CachePolicy::Ttl { ttl_ms: 300_000 })
        .retry_policy(RetryPolicy::new(5).with_exponential_backoff()),
    |_signal| get_json::<Vec<User>>("/users"),
    cx,
);
```

You can pass a `&str`, `String`, or `QueryKey` directly as the first argument because `QueryOptions` implements `From` for all three.

> [!WARNING] Caution
> The `QueryClient` must be initialized before calling `use_query`. If `cx.set_global::<QueryClient>()` was never called, the hook logs a warning in debug builds and falls back to a standalone entity with no shared caching or garbage collection, in every build mode. It never panics for a missing client.

## use_query_unsignalled

```rust
fn use_query_unsignalled<T, E, C, F, Fut>(
    key: QueryKey,
    cache_policy: CachePolicy,
    request_policy: RequestPolicy,
    fetcher: F,
    cx: &mut Context<C>,
) -> (Entity<QueryResource<T, E>>, Subscription)
where
    F: Fn() -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static,
```

The backward-compatible variant. The fetcher takes no signal argument: `Fn() -> Fut` instead of `Fn(QuerySignal) -> Fut`. This means your fetcher cannot observe cancellation.

Use this if you have existing fetch closures that do not need signal awareness. For new code, prefer `use_query` (the signal-accepting version).

```rust
use gpui_query::{use_query_unsignalled, CachePolicy, QueryKey, RequestPolicy};

let (entity, sub) = use_query_unsignalled(
    QueryKey::from("settings"),
    CachePolicy::Ttl { ttl_ms: 60_000 },
    RequestPolicy::LatestWins,
    || get_json::<Settings>("/settings"),
    cx,
);
```

## use_query_manual

```rust
fn use_query_manual<T, E, C>(
    key: QueryKey,
    cache_policy: CachePolicy,
    request_policy: RequestPolicy,
    cx: &mut Context<C>,
) -> (Entity<QueryResource<T, E>>, Subscription)
```

Sets up the entity and observation without starting a fetch. Use this when you need full control over when and how fetching happens. A brand-new key starts in `Idle` status with no data; a key already live in the shared `QueryClient` (mounted elsewhere, for example) returns the existing entity with its current status and data.

You would call `fetch_query` or `fetch_query_with_signal` later to trigger a fetch on your own schedule.

```rust
use gpui_query::{use_query_manual, fetch_query_with_signal, CachePolicy, QueryKey, RequestPolicy};

struct Dashboard {
    stats: Entity<QueryResource<Stats, MyError>>,
    _sub: Subscription,
}

impl Dashboard {
    fn new(cx: &mut Context<Self>) -> Self {
        let (stats, _sub) = use_query_manual(
            QueryKey::from("dashboard-stats"),
            CachePolicy::Ttl { ttl_ms: 30_000 },
            RequestPolicy::LatestWins,
            cx,
        );

        Self { stats, _sub }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        fetch_query_with_signal(&self.stats, |_signal| get_json("/stats"), cx);
    }
}
```

## use_query_with_policy

```rust
fn use_query_with_policy<T, E, C, F, Fut>(
    options: impl Into<QueryOptions>,
    fetcher: F,
    cx: &mut Context<C>,
) -> (Entity<QueryResource<T, E>>, Subscription)
where
    F: Fn(QuerySignal) -> Fut + Send + 'static,
    Fut: Future<Output = Result<Fetched<T>, E>> + Send + 'static,
```

Like `use_query`, but the fetcher returns `Result<Fetched<T>, E>` instead of `Result<T, E>`. Everything else matches `use_query`.

Use this when a response carries its own caching directive that should override the caller's per-query `CachePolicy` ("server wins"). On success, wrap your data in `Fetched`:

- `Fetched::new(data)`: keep the resource's existing cache policy.
- `Fetched::with_policy(data, policy)`: replace the resource's policy with the server's, effective immediately after the fetch resolves. Subsequent freshness and SWR checks use the server's TTL.

```rust
use gpui_query::{use_query_with_policy, CachePolicy, Fetched, QueryOptions};

async fn fetch_users() -> Result<Fetched<Vec<User>>, MyError> {
    let request = async {
        let resp = reqwest::get("https://api.example.com/users").await?;
        // Read the headers first: `json()` consumes `resp`.
        let policy = gpui_query_http::cache_policy_from_headers(resp.headers())
            .unwrap_or(CachePolicy::NoCache);
        Ok(Fetched::with_policy(resp.json().await?, policy))
    };
    TOKIO.spawn(request).await?
}

let (users, _sub) = use_query_with_policy(
    QueryOptions::new("users"),
    |_signal| fetch_users(),
    cx,
);
```

> [!TIP]
> The plain `Result<T, E>` `use_query` is unchanged. Reach for `use_query_with_policy` only when the server can return a `CachePolicy` (typically HTTP APIs with `Cache-Control` headers).

See the [HTTP caching guide](/docs/guides/http-caching/) for `cache_policy_from_headers`, and [Caching: server wins with `Fetched<T>`](/docs/guides/caching/#server-wins-with-fetched-t) for the full server-wins contract.

## fetch_query

```rust
fn fetch_query<T, E, C, F, Fut>(
    entity: &Entity<QueryResource<T, E>>,
    fetcher: F,
    cx: &mut Context<C>,
) where
    F: Fn() -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static,
```

Imperative refetch on an existing entity. The fetcher takes no signal. On failure, retries according to the entity's retry policy.

The call always runs in `QueryFetchMode::Normal`, and so do `fetch_query_with_signal` and `fetch_query_with_policy`. It respects the entity's cache policy and silently no-ops while the cached data is still fresh (default `Ttl { ttl_ms: 60_000 }`) or while a request is in flight under `IgnoreWhileLoading`. A fetch starts only once the cache policy allows it, or as a stale-while-revalidate background fetch. There is no forced variant, so a refresh button wired to `fetch_query` does nothing within the TTL.

```rust
fn handle_refresh(&mut self, cx: &mut Context<MyView>) {
    fetch_query(&self.users, || get_json("/users"), cx);
}
```

## fetch_query_with_signal

```rust
fn fetch_query_with_signal<T, E, C, F, Fut>(
    entity: &Entity<QueryResource<T, E>>,
    fetcher: F,
    cx: &mut Context<C>,
) where
    F: FnOnce(QuerySignal) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static,
```

Like `fetch_query`, but the fetcher receives a `QuerySignal`. The fetcher signature is `FnOnce(QuerySignal) -> Fut`.

Because the closure is `FnOnce`, it is consumed on the first call. Retries are not possible. If you need retry logic, use `use_query`, or `fetch_query` on a resource that has a [retry policy](/docs/guides/retry/#defaults).

```rust
fn handle_refresh(&mut self, cx: &mut Context<MyView>) {
    // Long fetchers can check signal.is_cancelled() between steps.
    fetch_query_with_signal(&self.users, |_signal| get_json("/users"), cx);
}
```

## fetch_query_with_policy

```rust
fn fetch_query_with_policy<T, E, C, F, Fut>(
    entity: &Entity<QueryResource<T, E>>,
    fetcher: F,
    cx: &mut Context<C>,
) where
    F: Fn() -> Fut + Send + 'static,
    Fut: Future<Output = Result<Fetched<T>, E>> + Send + 'static,
```

Like `fetch_query`, but the fetcher returns `Result<Fetched<T>, E>` so a server-derived `CachePolicy` can override the resource's policy on success. The fetcher takes no signal, same as `fetch_query`. On failure, retries according to the entity's retry policy.

Use this for imperative refetches whose response should update the cache policy, for example a manual refresh of an HTTP endpoint.

```rust
fn handle_refresh(&mut self, cx: &mut Context<MyView>) {
    fetch_query_with_policy(&self.users, fetch_users, cx);
}
```

See [`use_query_with_policy`](#use-query-with-policy) for the server-wins contract, and the [caching guide](/docs/guides/caching/#server-wins-with-fetched-t) for details.

## QueryResource

`QueryResource<T, E>` is the state container for a single query. It is stored as a GPUI entity and read during render. The type parameters are your data type `T` and error type `E` (defaults to `QueryError`).

### Reading state

| Method | Return type | Description |
|--------|-------------|-------------|
| `data()` | `Option<&T>` | The fetched data, if available |
| `error()` | `Option<&E>` | The last error, if any |
| `status()` | `QueryStatus` | Current lifecycle status |
| `is_loading()` | `bool` | `true` when status is `LoadingEmpty` or `LoadingWithData` |
| `has_data()` | `bool` | `true` when data is `Some` |
| `key()` | `&QueryKey` | The query's cache key |
| `cache_age_ms(now_ms)` | `Option<u64>` | Milliseconds since the last completed fetch (success or failure); `None` if no fetch has completed or the timestamp was cleared by `invalidate()`/`reset()` |
| `retry_count()` | `u32` | How many retries have been attempted in this cycle |

```rust
fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let users = self.users.read(cx);

    match users.status() {
        QueryStatus::LoadingEmpty => div().child("Loading..."),
        QueryStatus::Failure => div().child(format!("Error: {:?}", users.error())),
        _ => {
            if let Some(data) = users.data() {
                div().children(data.iter().map(|u| /* render user */ ))
            } else {
                div().child("No data")
            }
        }
    }
}
```

### Data lifecycle methods

| Method | Description |
|--------|-------------|
| `previous_data()` | Returns the previous data before the last successful update |
| `rollback_to_previous()` | Restores previous data, transitions to `Success`. Returns `false` if no previous data exists |
| `set_data(data)` | Optimistic update: stores current data as previous, sets new data |
| `clear_data()` | Moves current data to `previous_data` and clears it; status drops from `Success` to `Idle` |

`set_data()` is the core mechanism for optimistic updates. It stores the current data in `previous_data` so you can call `rollback_to_previous()` if the mutation fails. These methods do not notify on their own, so call `cx.notify()` to re-render.

```rust
// Optimistic update before a mutation
entity.update(cx, |r, cx| {
    r.set_data(optimistic_users.clone());
    cx.notify();
});

// If mutation fails, roll back
entity.update(cx, |r, cx| {
    r.rollback_to_previous();
    cx.notify();
});
```

### Cache and request control

| Method | Description |
|--------|-------------|
| `invalidate()` | Clears `last_updated_at`, causing the next fetch to bypass cache |
| `reset()` | Resets everything to `Idle`: data, error, status, retry count, signal |
| `cancel(error)` | Cancels the active request, sets status to `Cancelled`, stores the error |
| `cache_policy()` | Returns the current `CachePolicy` |
| `request_policy()` | Returns the current `RequestPolicy` |
| `cache_hits()` | Number of times cache short-circuited a fetch |
| `cancelled_count()` | Number of cancelled requests |
| `active_request_id()` | The `RequestId` of the in-flight request, if any |

```rust
// Invalidate to force a refetch on next mount
entity.update(cx, |r, _| {
    r.invalidate();
});

// Cancel an in-flight request
entity.update(cx, |r, cx| {
    r.cancel(MyError::Cancelled);
    cx.notify();
});
```

## QueryStatus

```rust
pub enum QueryStatus {
    Idle,              // No fetch has started
    LoadingEmpty,      // Fetch in progress, no data yet
    LoadingWithData,   // Fetch in progress, previous data still available
    Success,           // Fetch completed successfully
    Failure,           // Fetch failed
    Cancelled,         // Fetch was cancelled
}
```

The `is_loading()` method returns `true` for both `LoadingEmpty` and `LoadingWithData`. The distinction matters for UI: `LoadingWithData` means you can still show stale data while the fresh data loads.

## QueryOptions

```rust
let opts = QueryOptions::new("users")
    .cache_policy(CachePolicy::Ttl { ttl_ms: 300_000 })
    .request_policy(RequestPolicy::LatestWins)
    .retry_policy(RetryPolicy::new(3).with_exponential_backoff())
    .force();
```

`QueryOptions` implements `From<&str>`, `From<String>`, and `From<QueryKey>`, so you can pass a plain string when you do not need any customization.

| Builder method | Default | Description |
|---------------|---------|-------------|
| `cache_policy(p)` | `Ttl { ttl_ms: 60_000 }` | How cached data is treated |
| `request_policy(p)` | `LatestWins` | How concurrent requests are handled |
| `retry_policy(p)` | 3 retries, exponential backoff | Automatic retry on failure |
| `gc_time(ms)` | `300_000` (5 min) | Reserved: not consumed today. Cache retention is configured client-wide via `QueryClient::with_gc_time` |
| `force()` | `false` | Bypass cache on the mount fetch and override `refetch_on_mount: Never` |
| `keep_previous()` | `false` | Deprecated: never had an effect. A refetch already keeps the previous data |
| `refetch_on_mount` (field) | `RefetchTrigger::Always` | `Never` skips the mount fetch unless `force()` is set. `IfStale` and the default `Always` fetch on mount when not already loading: a fresh `Success` short-circuits, while `Idle`, stale or expired `Success`, and `Failure` refetch |
| `refetch_on_window_focus` (field) | `RefetchTrigger::Always` | Deprecated: window-focus refetching is not implemented |
| `refetch_on_reconnect` (field) | `RefetchTrigger::Always` | Deprecated: reconnect refetching is not implemented |

See [Caching](/docs/guides/caching/) for details on cache policies and GC behavior. See [Retry](/docs/guides/retry/) for retry configuration.

## QuerySignal

```rust
pub struct QuerySignal { /* Arc<AtomicBool> */ }

impl QuerySignal {
    pub fn cancel(&self);
    pub fn is_cancelled(&self) -> bool;
}
```

A cooperative cancellation token backed by `Arc<AtomicBool>`. Clones share the same underlying flag. When any clone calls `cancel()`, all clones observe `is_cancelled() == true`.

The library creates a fresh signal each time a fetch begins. The fetcher should check `is_cancelled()` periodically and abort early when possible.

```rust
use_query("large-dataset", |signal| async move {
    let mut results = vec![];
    for page in 0..100 {
        if signal.is_cancelled() {
            return Err(MyError::Cancelled);
        }
        let chunk = fetch_page(page).await?;
        results.extend(chunk);
    }
    Ok(results)
}, cx);
```

Signals are cancelled automatically when a newer request replaces an older one (the `LatestWins` request policy), or when you call `cancel()` or `reset()` on the resource.

## CachePolicy

```rust
pub enum CachePolicy {
    NoCache,                                    // Never cache
    Ttl { ttl_ms: u64 },                        // Cache for N milliseconds
    StaleWhileRevalidate { ttl_ms: u64, stale_ms: u64 }, // Serve stale, refetch in background
}
```

The default is `Ttl { ttl_ms: 60_000 }` (one minute).

- **NoCache**: every mount triggers a fresh fetch.
- **Ttl**: cached data is served if `cache_age_ms` is within `ttl_ms`. Once expired, a new fetch starts.
- **StaleWhileRevalidate**: cached data is served fresh within `ttl_ms`. Between `ttl_ms` and `ttl_ms + stale_ms`, the stale data is served while a background refetch runs. Past `ttl_ms + stale_ms`, the data is expired and a normal fetch with a loading state runs.

See [Caching](/docs/guides/caching/) for the full picture.

## RequestPolicy

```rust
pub enum RequestPolicy {
    LatestWins,           // New requests cancel older in-flight ones
    IgnoreWhileLoading,   // New requests are dropped while one is in-flight
}
```

The default is `LatestWins`. Use `IgnoreWhileLoading` when you want to avoid redundant network traffic and the first response is good enough.

## QueryFetchMode

```rust
pub enum QueryFetchMode {
    Normal,  // Respect cache policy
    Force,   // Always fetch, ignore cache
}
```

Set through `QueryOptions::force()`. `Normal` is the default. `Force` bypasses cache freshness checks and starts a new fetch, except under `RequestPolicy::IgnoreWhileLoading`: a request already in flight still blocks it, and the call returns `IgnoredWhileLoading`. A `use_query` mount starts nothing while a fetch is already loading, even with `force()`.

## QueryKey

```rust
let simple: QueryKey = QueryKey::from("users");
let compound: QueryKey = QueryKey::from(["users", "42", "posts"]);
```

Keys are hierarchical, modeled after TanStack Query's array keys. Internally stored as `Arc<[Arc<str>]>`, so cloning is a single atomic ref-count increment.

Two operations use this structure: exact match for cache lookups, and prefix match via `starts_with()` for cache invalidation. A key like `["users", "42"]` matches the prefix `["users"]` but not `["users", "43"]`.

`QueryKey` implements `From<&str>`, `From<String>`, `From<[&str; N]>`, `From<Vec<&str>>`, and `From<Vec<String>>`.
