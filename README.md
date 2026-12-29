# gpui-query

<p align="center"><img src="web/public/logo.png" width="120" alt="gpui-query logo" /></p>

Async state management for [GPUI](https://github.com/zed-industries/gpui), the framework behind the [Zed editor](https://zed.dev), inspired by [TanStack Query](https://tanstack.com/query).

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

GPUI renders synchronously on the main thread, so async data usually means tracking loading states, errors, caching, duplicate requests, retries, and cancellation by hand. With gpui-query you write a fetcher and read the result from an `Entity` in `render`.

## install

```toml
[dependencies]
gpui-query = { version = "0.3.1", features = ["hook"] }
```

Each layer has a feature flag and includes the ones above it:

| Feature | Adds |
|---|---|
| `core` | The serde-only state machine: `QueryResource`, `MutationResource`, `CachePolicy`, `RetryPolicy`, `QueryKey`. No GPUI, and it builds for `wasm32-unknown-unknown`. |
| `client` (default) | `QueryClient`, a GPUI `Global` with the cache, garbage collection, invalidation, observers, and diagnostics. |
| `hook` | `use_query`, `use_mutation`, `use_infinite_query`, and `use_query_select`. |
| `persist` | The async `Persister` trait, debounced saves, and restore on cold start. |

Versions up to 0.3.1 build against gpui 0.2.2, where an app starts with `Application::new().run(...)`. Later versions use gpui 0.3 and start through `gpui_platform`, as the examples here do.

For the state machine without GPUI:

```toml
[dependencies]
gpui-query = { version = "0.3.1", default-features = false, features = ["core"] }
```

## quick start

Set up the `QueryClient` when your app starts:

```rust,no_run
use gpui::BorrowAppContext;
use gpui_platform::application;
use gpui_query::QueryClient;

application().run(|cx| {
    cx.set_global(QueryClient::new());
});
```

Start a query when the view is created, and read it in `render`:

```rust,no_run
use gpui::{Context, Entity, Subscription};
use gpui_query::{use_query, QueryResource, QueryStatus};

#[derive(Clone)]
struct User;

#[derive(Clone, Debug)]
struct MyError;

async fn fetch_users() -> Result<Vec<User>, MyError> {
    Ok(vec![])
}

struct UsersView {
    users: Entity<QueryResource<Vec<User>, MyError>>,
    _subscription: Subscription,
}

impl UsersView {
    fn new(cx: &mut Context<Self>) -> Self {
        let (users, _subscription) =
            use_query("users", |_signal| async move { fetch_users().await }, cx);
        Self { users, _subscription }
    }

    fn label(&self, cx: &Context<Self>) -> &'static str {
        match self.users.read(cx).status() {
            QueryStatus::LoadingEmpty => "Loading...",
            QueryStatus::Success => "Got data",
            QueryStatus::Failure => "Error",
            _ => "Idle",
        }
    }
}
```

Keep the `Subscription` on the view. Dropping it stops re-renders.

## defaults

- Data is fresh for 60 seconds. `CachePolicy` can change that to another TTL, stale-while-revalidate, or no caching.
- `use_query` retries 3 times with exponential backoff. Mutations do not retry.
- A view that mounts during a fetch joins it. An explicit `fetch_query` replaces it, and the fetcher's `QuerySignal` tells the old one to stop.
- Successful data that no view uses stays cached for about 10 minutes after it was last fetched or opened, so reopening the view does not start from an empty loading state. `QueryClient::with_gc_time` changes the window, and `0` drops a query with its last view.
- Infinite queries keep at most 50 pages. A reopened one starts again from the first page if its pages are stale.

## docs

The full documentation is at <https://gpui-query.freeoxide.com/docs/>:

- [Queries](https://gpui-query.freeoxide.com/docs/api/queries/), [mutations](https://gpui-query.freeoxide.com/docs/api/mutations/), and [infinite queries](https://gpui-query.freeoxide.com/docs/api/infinite-queries/)
- [Caching](https://gpui-query.freeoxide.com/docs/guides/caching/) and [the `QueryClient` API](https://gpui-query.freeoxide.com/docs/api/query-client/)
- [Retry](https://gpui-query.freeoxide.com/docs/guides/retry/) and [error handling](https://gpui-query.freeoxide.com/docs/guides/error-handling/)
- [Persistence](https://gpui-query.freeoxide.com/docs/guides/persistence/) and [HTTP cache headers](https://gpui-query.freeoxide.com/docs/guides/http-caching/)
- [Item-level reference on docs.rs](https://docs.rs/gpui-query)

## companion crates

- [`gpui-query-persist`](crates/gpui-query-persist): `FilePersister`, an atomic disk cache in JSON or bincode.
- [`gpui-query-http`](crates/gpui-query-http): turns `Cache-Control` headers into a `CachePolicy` (RFC 9111), with an `HttpCache` that revalidates by ETag.

## claude code skills

Two [Claude Code](https://claude.com/claude-code) skills under [`skills/`](./skills) teach an assistant this API: `gpui-query` for hooks and caching, `gpui-query-extensions` for HTTP caching and persistence. From a clone:

```sh
mkdir -p ~/.claude/skills
cp -R skills/gpui-query skills/gpui-query-extensions ~/.claude/skills/
```

The [skills guide](https://gpui-query.freeoxide.com/docs/guides/claude-skills/) shows how to install them without cloning.

## license

MIT. See [LICENSE](LICENSE).
