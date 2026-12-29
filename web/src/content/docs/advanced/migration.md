---
title: Migrating from v1 to v2
lede: "The breaking and behavioral changes from gpui-query v1 to the options-first v2 API"
group: Advanced
order: 19
---

v2 has been the main crate since `0.1.1`. The v1 API is frozen in [`gpui-query-legacy`](https://crates.io/crates/gpui-query-legacy), which gets no further work. Hook names are the same in v2, but signatures, return types, and some defaults changed.

| Area | v1 | v2 |
| --- | --- | --- |
| Call style | Key, cache policy, request policy, fetcher | `QueryOptions` or a bare key, then the fetcher |
| `use_mutation` returns | `Entity` | `(Entity, Subscription)` |
| `use_infinite_query` returns | A triple with a refetch closure | `(Entity, Subscription)` |
| Fetcher signal | Optional | Always passed |
| `QueryClient::new` | Takes two policies | Takes nothing; use `with_policies` |
| `StaleWhileRevalidate` | `ttl_ms` | `ttl_ms` and `stale_ms` |
| Infinite `max_pages` | Unbounded | `Some(50)` |
| `QueryError` | No `Error` impl | `Display + Error` |
| Re-renders | On every internal change | On status changes and data writes |

## Hooks

Move the policies into `QueryOptions`, take the signal in the fetcher, and keep the `Subscription` on your view. Without it the view stops re-rendering.

```rust
// v1
// let entity = use_query("users", cache_policy, request_policy, fetcher, cx);

// v2
use gpui_query::hook::use_query;
use gpui_query::QueryOptions;

let (users, subscription) = use_query(
    QueryOptions::new("users")
        .cache_policy(cache_policy)
        .request_policy(request_policy),
    |signal| async move { fetch_users(signal).await },
    cx,
);
```

A key with default policies can be passed directly: `use_query("users", fetcher, cx)`. Long fetches should check `signal.is_cancelled()`; short ones can ignore the signal, because late results are discarded either way. If a fetcher cannot take the signal, `use_query_unsignalled` keeps the v1 shape.

`use_query_select` returns a second subscription for the mapped observer. Store both.

## Mutations

`use_mutation` takes its options first, and `()` means the defaults. The separate options-taking hook is gone. Mutations still do not retry unless you ask:

```rust
use gpui_query::hook::use_mutation;
use gpui_query::{MutationOptions, RetryPolicy};

let (entity, subscription) = use_mutation((), cx);

let (entity, subscription) = use_mutation(
    MutationOptions::default().retry_policy(RetryPolicy::new(2)),
    cx,
);
```

## Infinite queries

Set a cap that fits your UI with `max_pages(n)`, or call `unbounded_pages()` to get the v1 behavior back. The refetch closure is now the free function `fetch_next_page_infinite`.

## Client and cache

- `QueryClient::new(cache_policy, request_policy)` becomes `QueryClient::with_policies(cache_policy, request_policy)`.
- `remove_queries` no longer takes `cx`. `cancel_queries` is new.
- Add `stale_ms` to every `StaleWhileRevalidate`. v2 serves fresh data for `ttl_ms`, then stale data with a background refetch until `ttl_ms + stale_ms`. v1 ran the fetcher every time.
- Mutations are garbage collected in v2, on the client's GC time.

## Errors and rendering

`QueryError` now works with `?` and `anyhow`. Call `QueryError::sanitized()` where you convert server responses, so tokens do not reach logs or [DevTools](/docs/advanced/devtools/).

Retry attempts no longer re-render the view, so you can remove your own "did the status change?" guards.

## gpui 0.3

The next gpui-query release requires gpui 0.3. Your query code stays the same, but app startup and async tasks change. The [gpui 0.3 post](/blog/gpui-0-3/) covers both with before-and-after code.

## Not covered here

The `[0.1.0]` and `[0.1.1]` entries in the repository's `CHANGELOG.md` itemize the full redesign.
