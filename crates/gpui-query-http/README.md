# gpui-query-http

HTTP cache-header helpers for [gpui-query](https://crates.io/crates/gpui-query). Turn server cache headers into a [`CachePolicy`](https://docs.rs/gpui-query/latest/gpui_query/core/enum.CachePolicy.html) ("server wins") and layer an in-memory `HttpCache` over any HTTP client.

gpui-query's core cache policies (`NoCache`, `Ttl`, `StaleWhileRevalidate`) are caller-supplied. When the resource you are fetching is an HTTP response, the server already knows how long it should live: `Cache-Control: max-age=600, stale-while-revalidate=120`. This crate parses those headers into the right `CachePolicy` and adds a URL-keyed cache that revalidates with conditional `GET`s.

It depends on gpui-query's **`core`** feature only (no GPUI), so it is usable from any async context. `reqwest` is one *optional* backend, never a hard dependency.

## Install

```toml
[dependencies]
gpui-query-http = "0.1.0"
```

The default feature set is library-agnostic: parse headers and bring your own `HttpBackend`. To use the shipped reqwest backend:

```toml
[dependencies]
gpui-query-http = { version = "0.1.0", features = ["reqwest"] }
```

The usage examples also reference `gpui-query` (for `core::{CachePolicy, Fetched}`) and the `http` crate (for `HeaderMap`). Add them alongside if you haven't: `cargo add gpui-query http`, plus `cargo add reqwest@0.12` for the `ReqwestBackend` examples.

## What it does

- Header → policy ("server wins"): `cache_policy_from_headers` reads RFC 9111 `Cache-Control` directives and returns the matching `gpui_query::core::CachePolicy`.
- In-memory HTTP cache: `HttpCache<B>` wraps any `HttpBackend`. Fresh entries skip the network entirely, stale entries revalidate with `If-None-Match` / `If-Modified-Since`, and a `304 Not Modified` re-serves the cached body and refreshes the stored entry unless its own `Cache-Control` blocks caching. Responses with a `Vary` header are kept as separate variants per selecting header values, selected with `HttpCache::fetch_with_headers` (RFC 9111 section 4.1). `Vary: *` and malformed `Vary` values are not stored.
- Storage limits: by default at most 1,000 variants and 8 MiB per body are retained, evicting the least recently used variant at the cap. `with_max_entries` and `with_max_body_bytes` take `Option<usize>`, where `None` removes the limit and `Some(0)` stores nothing (an empty body still fits a zero body cap). The body cap bounds what the cache retains, not what a backend buffers while downloading, and an oversize body comes back uncacheable without evicting other entries to make room.
- Pluggable backend: `HttpBackend` abstracts a single conditional `GET`. The crate ships `ReqwestBackend` behind the `reqwest` feature; any other client can implement the trait and feed `HttpCache::new`.
- Serializable metadata: `CacheMeta` (ETag, `Last-Modified`, `stored_at`, `fresh_for`, `stale_for`) is serde-serializable, so you can store it. `HttpCache` itself starts empty on each run.
- Typed errors: `ParseError` (`InvalidMaxAge`, `InvalidStaleWhileRevalidate`) for malformed directives, `HttpError` for backend failures, poisoned mutexes, and spurious `304`s. A malformed `Cache-Control` never fails a fetch: `HttpCache::fetch` serves the body uncacheable and stores nothing, and so does a response with `Vary: *`, a malformed `Vary`, or a body over the size cap. `ParseError` surfaces only for direct callers of `cache_policy_from_headers`.

Parsing rules (priority order):

1. `no-store` or `no-cache` anywhere → `CachePolicy::NoCache`, regardless of position or malformed directives elsewhere.
2. `max-age=N` (seconds) → `CachePolicy::Ttl { ttl_ms: N * 1000 }`; add `stale-while-revalidate=M` → `CachePolicy::StaleWhileRevalidate { ttl_ms, stale_ms }`. Duplicated directives keep their first occurrence (RFC 9111 §4.2.1), and a delta-seconds too large for `u64` saturates instead of erroring (RFC 9111 §1.2.2).
3. Otherwise → `CachePolicy::NoCache`; malformed values surface as `ParseError`.

When both are set, `max-age` wins: `HttpCache` is a private cache, and RFC 9111 §5.2.2.10 scopes `s-maxage` to shared caches. `s-maxage` alone still sets the TTL. Directive names are matched case-insensitively and values may be quoted (`max-age="600"`).

## Usage

Parse the response headers inside your fetcher and hand the server's policy to `Fetched::with_policy`. The resource adopts the server's TTL ("server wins"):

```rust
use gpui_query_http::cache_policy_from_headers;
use gpui_query::core::{CachePolicy, Fetched};
use http::HeaderMap;

// `headers` comes from your HTTP response; `data` is the decoded body.
fn build_fetched(data: String, headers: &HeaderMap) -> Fetched<String> {
    let policy = cache_policy_from_headers(headers).unwrap_or(CachePolicy::NoCache);
    Fetched::with_policy(data, policy)
}
```

Return that `Fetched<T>` from a fetcher passed to [`gpui_query::use_query_with_policy`](https://docs.rs/gpui-query/latest/gpui_query/hook/fn.use_query_with_policy.html) (enable gpui-query's `hook` feature): the server policy replaces the caller-supplied policy for that resource immediately after a successful fetch.

For the cache layer, wrap any `HttpBackend`. `ReqwestBackend` needs a Tokio runtime on native targets, and GPUI does not provide one, so in a GPUI app spawn the fetch on a runtime you keep. With the `reqwest` feature:

```rust,no_run
use gpui_query_http::{HttpCache, ReqwestBackend};

async fn example() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cache = HttpCache::new(ReqwestBackend::from_client(reqwest::Client::new()));

    // Fresh hit → no network call; stale → conditional GET; 304 → cached body.
    let (body, policy, meta) = cache.fetch("https://example.test/data").await?;
    let _ = (body, policy, meta);
    Ok(())
}
```

Pass request headers when responses vary on them. `fetch` sends no selecting headers, so it only matches variants stored that way; `fetch_with_headers` selects the variant whose `Vary` values match and forwards the headers to the backend. Caller-supplied `If-None-Match` and `If-Modified-Since` headers are stripped before sending because the cache owns revalidation, and only the cache's own conditionals are inserted:

```rust,no_run
use gpui_query_http::{HttpCache, ReqwestBackend};
use http::HeaderMap;

async fn example() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cache = HttpCache::new(ReqwestBackend::from_client(reqwest::Client::new()));
    let mut headers = HeaderMap::new();
    headers.insert(http::header::ACCEPT_LANGUAGE, "en".parse().unwrap());
    let (body, policy, meta) =
        cache.fetch_with_headers("https://example.test/data", &headers).await?;
    let _ = (body, policy, meta);
    Ok(())
}
```

## WebAssembly

The crate compiles for `wasm32-unknown-unknown` with the default feature set and with the `reqwest` feature; the same feature flags work on both targets. Header parsing works there, but `HttpCache` fetches read `SystemTime::now`, which panics on this target. On wasm, `ReqwestBackend` runs on reqwest's browser-fetch backend and TLS is the browser's job. The `rustls-tls` feature that `reqwest` enables for native use is inert there, so it is harmless to leave on.

For custom backends, `HttpBackend::fetch` bounds its returned future with `MaybeSend` (exported at the crate root) instead of `Send`. On native targets `MaybeSend` is exactly `Send`, so an existing impl written with `+ Send` keeps compiling unchanged. Use `+ MaybeSend` only when a backend must compile on both native and wasm: browser-fetch futures on `wasm32` (reqwest's included) hold JS values and are therefore `!Send`, so a `+ Send` bound would not compile there. Backends that can send arbitrary request headers should override `HttpBackend::fetch_with_headers` to forward them and return `true` from `forwards_request_headers`; the trait default delegates to `fetch`, drops them, and keeps the default `false`. When a backend reports `false` and the request carries headers, the cache declines to store a `Vary` response (and evicts the variant on a `304` that updates `Vary`), returning `CachePolicy::NoCache` with the body instead of poisoning a variant.

```rust,no_run
use std::future::Future;

use gpui_query_http::{BackendResponse, Conditionals, HttpBackend, MaybeSend};

#[derive(Debug)]
struct MyError;

impl std::fmt::Display for MyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GET failed")
    }
}

impl std::error::Error for MyError {}

struct MyBackend;

impl HttpBackend for MyBackend {
    type Error = MyError;

    fn fetch(
        &self,
        _url: &str,
        _conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, MyError>> + MaybeSend {
        async { Err(MyError) }
    }
}
```

## Links

- Website: <https://gpui-query.freeoxide.com>
- Docs: <https://docs.rs/gpui-query-http>
- Source: <https://github.com/freeoxide/gpui-query>
- gpui-query: <https://crates.io/crates/gpui-query>
- RFC 9111 (HTTP Caching): <https://www.rfc-editor.org/rfc/rfc9111>

## Author

**hmziqrs**

- Website: <https://hmziq.rs>
- GitHub: <https://github.com/hmziqrs>
- X: <https://x.com/hmziqrs>

## License

MIT. See the [LICENSE](../../LICENSE) file for details.
