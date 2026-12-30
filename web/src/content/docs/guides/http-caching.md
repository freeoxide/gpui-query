---
title: HTTP cache headers
lede: "Turn a server's Cache-Control into a gpui-query CachePolicy (server wins) and persist ETags for cheap 304 refetches with gpui-query-http."
group: Guides
order: 11
---

The companion crate `gpui-query-http` turns your server's HTTP cache headers into a gpui-query `CachePolicy`. Two pieces: a parser that derives the policy from response headers, and an in-memory `HttpCache` you can layer over any HTTP client. The server drives cache TTLs, and a stale entry can be refreshed with a cheap `304 Not Modified`.

```sh
cargo add gpui-query-http
```

The examples that use `ReqwestBackend` also need its feature and `reqwest` itself:

```sh
cargo add gpui-query-http --features reqwest
cargo add reqwest@0.12
```

`HttpCache` works on any executor, but `reqwest` needs a [Tokio runtime](/docs/api/queries/#use-query). Inside a hook fetcher, run `cache.fetch` with `TOKIO.spawn`.

## Server wins

A fetcher normally returns `Result<T, E>` and the resource keeps whatever `CachePolicy` the caller asked for. When the server knows better (it sent `Cache-Control: max-age=30`, after all), return `Result<Fetched<T>, E>` from a `*_with_policy` hook and the server's policy overrides the caller's on success.

Parse the response headers with `cache_policy_from_headers`, hand the result to `Fetched::with_policy`, and consume the resource with `use_query_with_policy`:

```rust
use gpui_query::core::{CachePolicy, Fetched};
use gpui_query::hook::use_query_with_policy;
use gpui_query_http::cache_policy_from_headers;

async fn fetch_user(id: u64) -> Result<Fetched<User>, MyError> {
    let resp = my_client.get(&format!("/users/{id}")).await?;
    let policy = cache_policy_from_headers(resp.headers())
        .unwrap_or(CachePolicy::NoCache);
    Ok(Fetched::with_policy(resp.json::<User>().await?, policy))
}
```

The resource adopts the server's TTL for as long as that value is fresh. `use_query_with_policy` is the server-wins variant of `use_query`; on refetch, `fetch_query_with_policy` reapplies the same override.

> [!NOTE]
> If `cache_policy_from_headers` returns an error (such as a malformed `max-age`), fall back to `CachePolicy::NoCache` rather than surfacing the parse error to the user. A `no-store` response is never an error; it maps cleanly to `NoCache`.

## cache_policy_from_headers rules

`cache_policy_from_headers(headers: &http::HeaderMap) -> Result<CachePolicy, ParseError>` reads `Cache-Control` per [RFC 9111]. Rules, in priority order:

1. `Cache-Control: no-store` or `no-cache` (bare or any value) → `CachePolicy::NoCache`. These win immediately: a malformed directive that follows them (`no-store, max-age=abc`) must not surface as a parse error.
2. `Cache-Control: max-age=N` (seconds) → `CachePolicy::Ttl { ttl_ms: N * 1000 }`. If `stale-while-revalidate=M` is also present → `CachePolicy::StaleWhileRevalidate { ttl_ms: N * 1000, stale_ms: M * 1000 }`.
3. Otherwise → `CachePolicy::NoCache` (no usable cache directives).

Four specifics:

- `s-maxage` (the shared-cache directive) is a fallback: it applies only when `max-age` is absent, since this is a private cache.
- Directive names are matched case-insensitively (`Max-Age=60` works).
- Values may be quoted (`max-age="600"`).
- Multiple `Cache-Control` headers combine; unknown directives (`public`, `private`) are ignored.

The three variants map exactly onto the policies described in [Caching](/docs/guides/caching/):

```rust
pub enum CachePolicy {
    NoCache,
    Ttl { ttl_ms: u64 },
    StaleWhileRevalidate { ttl_ms: u64, stale_ms: u64 },
}
```

## HttpCache over any backend

`HttpCache<B>` is a URL-keyed in-memory cache layered over an `HttpBackend`. Fresh entries short-circuit the network entirely; stale entries are revalidated with conditional headers and a `304 Not Modified` re-serves the cached body without a new transfer.

```rust
use gpui_query_http::{HttpCache, ReqwestBackend};

let backend = ReqwestBackend::from_client(client);
let cache: HttpCache<ReqwestBackend> = HttpCache::new(backend);

let (body, policy, meta) = cache.fetch("https://api.example.com/users/42").await?;
```

`HttpCache::fetch(&self, url: &str) -> Result<(Bytes, CachePolicy, Option<CacheMeta>), HttpError>` returns the body, the policy in effect for this response, and the cached `CacheMeta` when the entry is cacheable.

`HttpCache::fetch_with_headers(&self, url: &str, request_headers: &http::HeaderMap)` returns the same triple and also takes the request headers used for `Vary` matching. `fetch` delegates to it with an empty header map, so pass selecting headers such as `Accept-Language` through `fetch_with_headers` when your API varies responses by header.

Storage sits behind a single `Mutex`: metadata and body for one entry are stored and replaced together, and guards are cloned out and dropped before any `.await`. `HttpCache::new` defaults to 1,000 stored variants and an 8 MiB per-body cap. Tune both at construction with the consuming builders `with_max_entries(Some(1_000))` and `with_max_body_bytes(Some(8 * 1024 * 1024))`; pass `None` to either builder for no limit on that axis. A body over the cap is still returned to the caller, with `CachePolicy::NoCache` and `None` meta, but nothing is stored for it.

`Vary` support: a cacheable `200` response that sends `Vary` stores one variant per distinct set of selecting header values, and a later request matches only the variant whose snapshot equals its own headers. A `304` refreshes the matched variant only. `Vary: *` and malformed `Vary` values are served to the caller but never stored.

### The `HttpBackend` trait

`HttpBackend` is a trait that abstracts a single conditional `GET`. The crate ships one optional backend, `ReqwestBackend`, behind the `reqwest` cargo feature; `reqwest` is never a hard dependency. Any other request library can implement `HttpBackend` and plug into `HttpCache::new`:

```rust
pub trait HttpBackend: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;
    fn fetch(
        &self,
        url: &str,
        conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, Self::Error>> + MaybeSend;
    fn forwards_request_headers(&self) -> bool {
        false
    }
    fn fetch_with_headers(
        &self,
        url: &str,
        conditionals: Conditionals,
        request_headers: &http::HeaderMap,
    ) -> impl Future<Output = Result<BackendResponse, Self::Error>> + MaybeSend {
        async move { self.fetch(url, conditionals).await }
    }
}
```

The future is bound by `MaybeSend` (re-exported from `gpui_query_http`): exactly `Send` on native targets, a no-op bound on `wasm32`, so browser backends whose JS-interop futures are `!Send` still implement `HttpBackend`. Dispatch is static (`HttpCache<B: HttpBackend>`), so there is no `Box<dyn>` overhead, and the cache never requires `tokio`.

`HttpBackend::fetch_with_headers` has a default body that delegates to `fetch`, so existing implementations keep compiling. That default drops the request headers, so a real backend must override it, forward the headers, and return `true` from `forwards_request_headers`. When a backend reports `false` and the request carries headers, the cache fails closed: it declines to store a `Vary` response and evicts the variant on a `304` that updates `Vary`, returning `CachePolicy::NoCache` instead of poisoning a variant. `ReqwestBackend` forwards headers and strips caller-supplied `If-None-Match` and `If-Modified-Since` because the cache owns revalidation, then inserts only its own conditionals.

## Persisting ETags

`CacheMeta` is the HTTP cache metadata extracted from a response. It holds the validators a backend resends to make a refetch cheap:

```rust
pub struct CacheMeta {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub stored_at: std::time::SystemTime,
    pub fresh_for: Duration,
    pub stale_for: Duration,
}
```

With the `persist` feature on `gpui-query`, attach a serialized `CacheMeta` to a fetched value with `Fetched::with_meta`. It lands in `PersistedEntry::meta` and is saved with the entry:

```rust
use gpui_query::core::Fetched;

let fetched = Fetched::with_policy(data, policy)
    .with_meta(serde_json::to_value(&meta).unwrap());
```

`HttpCache` starts empty after a restart and cannot load saved metadata, so its first fetch of a URL is a full request. To revalidate sooner, read `meta` from the snapshot that [`load_persisted`](/docs/guides/persistence/#restore-on-cold-start) returns, build the headers with `Conditionals::from_meta`, and send the request yourself.

## Next steps

- [Caching](/docs/guides/caching/): how `NoCache`, `Ttl`, and `StaleWhileRevalidate` decide freshness.
- [Persistence](/docs/guides/persistence/): how `meta` travels through `PersistedEntry` and back via `hydrate`.
