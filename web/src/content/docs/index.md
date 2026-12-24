---
title: Introduction
lede: "gpui-query loads, caches, retries and shares async data between the views of a GPUI app. Install it and find the page for each task."
order: 0
---

gpui-query loads async data for the views of a GPUI app, keeps it in a cache and shares it between views. GPUI is the framework behind the Zed editor. The API follows the patterns of TanStack Query.

```sh
cargo add gpui-query --features hook
```

After [installation](/docs/getting-started/installation/), the [quick start](/docs/getting-started/quick-start/) shows a first query and a first mutation.

## Find the page you need

| Task | Use | Page |
| --- | --- | --- |
| Load data and show it | `use_query` | [Queries](/docs/api/queries/) |
| Save a change | `use_mutation` | [Mutations](/docs/api/mutations/) |
| Load a long list page by page | `use_infinite_query` | [Infinite queries](/docs/api/infinite-queries/) |
| Choose how long data stays fresh | `CachePolicy` | [Caching](/docs/guides/caching/) |
| Name queries and group them | `QueryKey` | [Query keys](/docs/guides/query-keys/) |
| Refetch or remove cached data | `QueryClient` | [QueryClient](/docs/api/query-client/) |
| Retry failed requests | `RetryPolicy` | [Retry](/docs/guides/retry/) |
| Show errors | `QueryStatus::Failure` | [Error handling](/docs/guides/error-handling/) |
| Keep data between launches | `persist_with` | [Persistence](/docs/guides/persistence/) |
| Follow the server's cache headers | `gpui-query-http` | [HTTP cache headers](/docs/guides/http-caching/) |
| Inspect the cache | `diagnostics` | [Devtools](/docs/advanced/devtools/) |

## Before you start

- [gpui-query vs. raw async](/docs/advanced/comparison/) shows the same view written with `cx.spawn` and with gpui-query.
- [Migration](/docs/advanced/migration/) lists what to change when you update from an older version.
