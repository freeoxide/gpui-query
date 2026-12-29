---
title: Caching
lede: "Configure caching in gpui-query: how NoCache, Ttl, and StaleWhileRevalidate policies decide when data is fresh, stale, or refetched in the background."
group: Guides
order: 7
---

Every query in gpui-query has a cache policy. The policy determines whether a fetch happens at all, and whether stale data gets served while a refetch runs in the background. Picking a policy is how you trade data freshness against request volume.

## Cache policies

There are three variants of `CachePolicy`. The default is `Ttl { ttl_ms: 60_000 }`, a 60-second TTL. You can override it per query or set a different default when constructing the [QueryClient](/docs/api/query-client/).

### NoCache

```rust
CachePolicy::NoCache
```

Every access triggers a fresh fetch. Data from a successful fetch is stored on the resource, but never served as a cache hit on a later access. Use this for data that changes constantly and where showing a stale value is worse than showing nothing.

The practical effect: `begin_request` never returns `CacheHit`. Under `IgnoreWhileLoading` with a request already in flight it still returns `IgnoredWhileLoading`.

### Ttl

```rust
CachePolicy::Ttl { ttl_ms: 30_000 }
```

Data is fresh for `ttl_ms` milliseconds after it was last fetched. While fresh, accessing the query returns `CacheHit` and skips the network entirely. After the TTL expires, the next access starts a new fetch.

This is the default policy.

### StaleWhileRevalidate

```rust
CachePolicy::StaleWhileRevalidate { ttl_ms: 30_000, stale_ms: 60_000 }
```

This policy splits the cache lifetime into two windows.

**Fresh window** (0 to `ttl_ms`): data is served from cache. No fetch happens. Same as `Ttl`.

**Stale window** (`ttl_ms` to `ttl_ms + stale_ms`): cached data is returned immediately, and a background refetch starts. The caller gets `StaleCacheHit` with a `request_id` for the background fetch.

**Expired** (past `ttl_ms + stale_ms`): the data is too old to serve. A normal fetch happens, same as a cache miss.

Use this when your UI benefits from showing slightly outdated data rather than flashing a loading spinner. Feed timelines, dashboards, and list views are common candidates.

## How freshness is decided

`CachePolicy` exposes six methods that control the caching decision internally. You normally do not call these yourself (the library does).

- **`is_fresh(age_ms)`** - returns `true` when `age_ms` is within the TTL window
- **`is_stale_but_serveable(age_ms)`** - returns `true` when the age is past TTL but within the stale window (only `StaleWhileRevalidate`)
- **`is_expired(age_ms)`** - returns `true` when the age exceeds the total valid window. `NoCache` always returns `true`
- **`can_short_circuit()`** - whether the policy can ever skip a fetch (true for `Ttl` and `StaleWhileRevalidate`; a pure policy check with no freshness condition)
- **`can_serve_stale()`** - whether stale data can be served (true only for `StaleWhileRevalidate`)
- **`total_valid_ms()`** - returns `ttl_ms + stale_ms` for SWR, `ttl_ms` for `Ttl`, `None` for `NoCache`

The freshness half of those two decisions lives in the resource: `should_short_circuit_cache(now_ms)` and `should_serve_stale_and_revalidate(now_ms)` combine the policy checks with the age of the data.

## Setting the policy

Pass the policy when creating a `QueryClient` to set the app-wide default.

```rust
cx.set_global(QueryClient::with_policies(
    CachePolicy::StaleWhileRevalidate { ttl_ms: 30_000, stale_ms: 60_000 },
    RequestPolicy::LatestWins,
));
```

Override per query through `QueryOptions`:

```rust
let opts = QueryOptions::new(QueryKey::from(["notifications"]))
    .cache_policy(CachePolicy::NoCache);
```

Or use `resource_with_policies` on the client directly:

```rust
let entity = client.resource_with_policies::<Vec<Notification>, MyError>(
    QueryKey::from(["notifications"]),
    CachePolicy::NoCache,
    RequestPolicy::LatestWins,
    cx,
);
```

## Request deduplication

When multiple parts of your app request the same key at the same time, the `RequestPolicy` decides what happens.

### LatestWins (default)

A new request cancels the in-flight one and starts fresh. This is the right choice when you always want the most recent data and do not care about wasting the earlier request.

```rust
RequestPolicy::LatestWins
```

### IgnoreWhileLoading

If a request is already in progress, new requests for the same key are ignored. The original request runs to completion. Use this when fetches are idempotent and you want to avoid redundant work.

```rust
RequestPolicy::IgnoreWhileLoading
```

## What happened: QueryBeginResult

When you call `begin_request` on a resource, the return value tells you what happened.

```rust
pub enum QueryBeginResult {
    Started { request_id, status, replaced_request_id },
    CacheHit,
    StaleCacheHit { request_id, status, replaced_request_id },
    IgnoredWhileLoading { active_request_id },
}
```

- **`Started`** - a new fetch was kicked off. `replaced_request_id` is `Some` if this request cancelled a previous one (under `LatestWins`).
- **`CacheHit`** - the cache is fresh, no fetch needed. Use the cached data.
- **`StaleCacheHit`** - data is stale but still serveable. Return the stale data to the UI immediately, then use the `request_id` to run a background fetch.
- **`IgnoredWhileLoading`** - a request was already running and the policy is `IgnoreWhileLoading`.

## Forcing a refetch

`QueryFetchMode` controls whether the cache is consulted.

- **`Normal`** (default) - respects the cache policy. Returns `CacheHit` if fresh.
- **`Force`** - bypasses cache freshness. Always starts a new fetch. Still respects `IgnoreWhileLoading` if a request is already in flight.

Use `Force` when a query's mount fetch must bypass freshness checks. On a remount, `use_query` with `force()` fetches even a fresh `Success` entry (unless a fetch is already loading); without `force()`, the mount trigger and cache policy decide. For pull-to-refresh or a manual reload button, drive the fetch yourself with `prepare_fetch_query` (below).

```rust
use gpui_query::{use_query, QueryKey, QueryOptions};

let (entity, _sub) = use_query(
    QueryOptions::new(QueryKey::from(["users", "42"])).force(),
    |_signal| async move { fetch_user(42).await },
    cx,
);
```

For a manual forced fetch outside the hooks, `client.prepare_fetch_query::<UserData, MyError>(key, cx)` takes only the key and `cx`, runs with the client's default policies, and returns `Option<PreparedFetch<T, E>>`. It returns `None` when `IgnoreWhileLoading` defers to a request already in flight.

## Bulk operations on QueryClient

The [QueryClient](/docs/api/query-client/) has bulk methods that operate across all resources matching a filter. These use `QueryKeyFilter` to select which queries to touch.

### Invalidation

`invalidate_queries` clears cache freshness on matching resources. The next access to those queries will trigger a refetch. It does not cancel in-flight requests.

```rust
cx.update_global::<QueryClient, _>(|client, cx| {
    client.invalidate_queries(&QueryKeyFilter::Prefix(&QueryKey::from(["users"])), cx);
});
```

This is the standard pattern after a mutation: invalidate the affected query prefix so the next read fetches fresh data.

### Removal

`remove_queries` drops matching resources from the registry entirely. Unlike invalidation, which keeps the entity and expires its cache, removal deletes the registry entry only; the entity itself stays alive until the last strong handle elsewhere (such as a view holding the `Entity` returned by `use_query`) is dropped.

```rust
client.remove_queries(&QueryKeyFilter::All);
```

### QueryKeyFilter variants

- **`Exact(&key)`** - matches only the exact key
- **`Prefix(&key)`** - matches all keys that start with the given prefix segments
- **`All`** - matches every key

Prefix matching is hierarchical. `Prefix(&QueryKey::from(["users"]))` matches `["users"]`, `["users", "42"]`, and `["users", "42", "posts"]`.

## Optimistic updates

Sometimes you want to update the UI before the server confirms the change. `set_query_data` writes a value directly into the cache, storing the previous value for rollback.

```rust
cx.update_global::<QueryClient, _>(|client, cx| {
    client.set_query_data::<Vec<User>, MyError>(key.clone(), updated_user_list, cx);
});
```

`QueryClient` has no dedicated rollback method. Capture the previous value with `get_query_data` before the optimistic write, then restore it if the mutation fails:

```rust
let previous = cx.update_global::<QueryClient, _>(|client, cx| {
    let previous = client.get_query_data::<Vec<User>, MyError>(&key, cx);
    client.set_query_data::<Vec<User>, MyError>(key.clone(), optimistic_data, cx);
    previous
});

// ... later, if the mutation fails ...
if let Some(previous) = previous {
    cx.update_global::<QueryClient, _>(|client, cx| {
        client.set_query_data::<Vec<User>, MyError>(key.clone(), previous, cx);
    });
}
```

Restoring through `set_query_data` notifies observers and marks the persist snapshot, so mounted views re-render and the rollback is persisted. Calling `rollback_to_previous()` on the resource entity restores the same value but does not notify observers.

## Garbage collection

[QueryClient](/docs/api/query-client/) keeps a query after the last view using it closes. Reopen the view and fresh data is reused without a fetch, while stale data shows during the refetch. Prefetched data and values written with `set_query_data` stay cached the same way with no view mounted, and a fetch that is still running when its view closes finishes into the cache.

How long an unused query stays depends on its state. The time counts from the last fetch or mount, or from the last sweep that found the query in use, not from the moment the view closes:

| State | Kept for |
| --- | --- |
| `Success` | Twice the GC time, or longer while a stale-while-revalidate policy can still serve it |
| `Idle`, `Failure`, `Cancelled` | The GC time |
| Loading | Twice the GC time while something is still running the fetch, otherwise until the next sweep |
| Anything under `NoCache` | Not kept |

A query that is still in use is never collected. An infinite query is reused only while its pages are fresh; a stale or failed list starts again from the first page.

The GC time is 5 minutes by default. It applies to the whole client, so set it before the client creates any query:

```rust
cx.set_global(
    QueryClient::with_policies(cache_policy, request_policy)
        .with_gc_time(10 * 60 * 1_000),
);
```

Values below 1,000 ms count as 1,000 ms, except `0`, which turns retention off: a query is dropped with its last handle. The `gc_time_ms` field on `QueryOptions` and its `.gc_time()` builder are reserved and have no effect.

Sweeps run on a timer while the cache holds unused queries, and during normal use of the client. To run one yourself, call `gc`, or `gc_with_time(now_ms, cx)` if you already hold a timestamp:

```rust
cx.update_global::<QueryClient, _>(|client, cx| client.gc(cx));
```

Each `(T, E)` type holds at most 10,000 queries. Past that, the oldest unused ones are evicted first.

## Server wins with `Fetched<T>`

A fetcher normally returns `Result<T, E>`, and the resource uses whatever `CachePolicy` the caller supplied through `QueryOptions`. That policy is decided entirely on the client.

Sometimes the server knows better. A `Cache-Control: max-age=30` response header is more authoritative than a TTL you guessed at compile time. The `*_with_policy` hooks let a fetcher return `Result<Fetched<T>, E>` instead, carrying a server-derived `CachePolicy` that overrides the caller's per-query policy once the fetch resolves successfully.

- **`use_query_with_policy(options, fetcher, cx)`** - same shape as `use_query` (options-first, signal-accepting fetcher, returns `(Entity<QueryResource<T, E>>, Subscription)`), but the fetcher returns `Result<Fetched<T>, E>`.
- **`fetch_query_with_policy(&entity, fetcher, cx)`** - same shape as `fetch_query`, but the fetcher returns `Result<Fetched<T>, E>`.

`Fetched<T>` has three constructors:

```rust
// No override: the resource keeps the caller's policy.
Fetched::new(data)

// Override: the resource's policy is replaced with the server's.
Fetched::with_policy(data, policy: CachePolicy)

// (`persist` feature) Attach opaque metadata that flows into PersistedEntry::meta.
Fetched::with_meta(self, meta)
```

A fetcher that parses only the response headers can push that TTL back into the resource:

```rust
use gpui_query::{
    use_query_with_policy, CachePolicy, Fetched, QueryKey, QueryOptions,
};
use gpui_query_http::cache_policy_from_headers;

let (entity, _sub) = use_query_with_policy(
    QueryOptions::new(QueryKey::from(["notifications"])),
    |_signal| async {
        let request = async {
            let resp = reqwest::get("https://api.example.com/notifications").await?;
            let policy = cache_policy_from_headers(resp.headers())
                .unwrap_or(CachePolicy::NoCache);
            Ok::<_, MyError>(Fetched::with_policy(resp.json::<Vec<Notification>>().await?, policy))
        };
        TOKIO.spawn(request).await?
    },
    cx,
);
```

`TOKIO` is the [Tokio runtime](/docs/api/queries/#use-query) that `reqwest` needs.

The server policy replaces the resource's stored policy immediately after `complete_success`, so subsequent freshness and SWR checks use the server's TTL. Returning `Fetched::new(data)` (or using the plain `Result<T, E>` hooks) leaves the caller's policy untouched. Server-wins is strictly opt-in.

`Fetched::with_meta` requires the `persist` feature. The opaque `meta` flows into `PersistedEntry::meta` when the resource is persisted, so it survives a cold start. See [Persistence](/docs/guides/persistence/). For the full HTTP `Cache-Control` and ETag flow, see [HTTP caching](/docs/guides/http-caching/).

## Putting it together

A typical setup looks like this:

```rust
// App-wide defaults: 30s TTL with 60s stale window, latest-wins dedup, 10-minute GC
cx.set_global(
    QueryClient::with_policies(
        CachePolicy::StaleWhileRevalidate { ttl_ms: 30_000, stale_ms: 60_000 },
        RequestPolicy::LatestWins,
    )
    .with_gc_time(10 * 60 * 1_000),
);
```

Then override per query as needed. A real-time notifications feed might use `NoCache`. A rarely-changing config endpoint might use `Ttl { ttl_ms: 300_000 }`.

See [Queries](/docs/api/queries/) for how to define queries that use these policies, [QueryClient](/docs/api/query-client/) for the full client API, and [Error Handling](/docs/guides/error-handling/) for what happens when a fetch fails.
