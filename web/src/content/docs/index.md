---
title: Introduction
lede: "gpui-query loads, caches, retries and shares async data between the views of a GPUI app. Install it and find the page for each task."
order: 0
---

gpui-query loads async data for the views of a GPUI app, keeps it in a cache and shares it between views. GPUI is the framework behind the Zed editor. The API follows the patterns of TanStack Query.

The [installation](/docs/getting-started/installation/) page covers feature flags and setup. The [quick start](/docs/getting-started/quick-start/) shows a first query and a first mutation.

```sh
cargo add gpui-query --features hook
```

## Find the page you need

| Task | Use |
| --- | --- |
| [Load data and show it](/docs/api/queries/) | `use_query` |
| [Save a change](/docs/api/mutations/) | `use_mutation` |
| [Load a list in pages](/docs/api/infinite-queries/) | `use_infinite_query` |
| [Set how long data is fresh](/docs/guides/caching/) | `CachePolicy` |
| [Name and group queries](/docs/guides/query-keys/) | `QueryKey` |
| [Refetch or clear data](/docs/api/query-client/) | `QueryClient` |
| [Retry failed requests](/docs/guides/retry/) | `RetryPolicy` |
| [Show errors](/docs/guides/error-handling/) | `QueryError` |
| [Save the cache to disk](/docs/guides/persistence/) | `persist_with` |
| [Follow HTTP cache headers](/docs/guides/http-caching/) | `gpui-query-http` |
| [Inspect the cache](/docs/advanced/devtools/) | `diagnostics` |

## Move to gpui-query

- [gpui-query vs. raw async](/docs/advanced/comparison/) shows the same view written with `cx.spawn` and with gpui-query.
- [Migrating from v1 to v2](/docs/advanced/migration/) is for apps that still use the v1 API.
