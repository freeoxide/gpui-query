use std::sync::Mutex;
use std::time::Duration;

use bytes::Bytes;
use gpui_query::core::CachePolicy;
use http::HeaderMap;

use super::support::backends::{InterleavedBackend, MockBackend, Step};
use super::support::responses::{resp_200, resp_200_with_etag};
use super::support::seeding::{stored_body, stored_meta};
use crate::backend::BackendResponse;
use crate::cache::HttpCache;

#[tokio::test]
async fn two_hundred_stores_body_and_meta() {
    let backend = MockBackend::new(vec![Ok(resp_200("hello", "max-age=600"))]);
    let cache = HttpCache::new(backend);

    let (body, policy, meta) = cache.fetch("https://example.test/a").await.unwrap();
    assert_eq!(body, Bytes::from_static(b"hello"));
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
    let meta = meta.expect("200 with cacheable policy yields meta");
    assert_eq!(meta.fresh_for, Duration::from_secs(600));
    assert_eq!(meta.stale_for, Duration::ZERO);
}

#[tokio::test]
async fn fresh_entry_short_circuits_no_backend_call() {
    let backend = MockBackend::new(vec![
        Ok(resp_200("first", "max-age=600")),
        Ok(resp_200("should-not-happen", "max-age=1")),
    ]);
    let cache = HttpCache::new(backend);

    let (body1, policy1, _) = cache.fetch("https://example.test/b").await.unwrap();
    assert_eq!(body1, Bytes::from_static(b"first"));
    assert_eq!(policy1, CachePolicy::Ttl { ttl_ms: 600_000 });

    let (body2, policy2, _) = cache.fetch("https://example.test/b").await.unwrap();
    assert_eq!(
        body2,
        Bytes::from_static(b"first"),
        "fresh hit serves cached body"
    );
    assert_eq!(policy2, CachePolicy::Ttl { ttl_ms: 600_000 });

    assert_eq!(cache.backend.calls(), 1);
    assert_eq!(
        cache.backend.remaining(),
        1,
        "second canned response untouched"
    );
}

#[tokio::test]
async fn no_store_returns_no_cache_and_stores_nothing() {
    let backend = MockBackend::new(vec![Ok(resp_200("ephemeral", "no-store"))]);
    let cache = HttpCache::new(backend);

    let (body, policy, meta) = cache.fetch("https://example.test/d").await.unwrap();
    assert_eq!(body, Bytes::from_static(b"ephemeral"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none(), "no-store must not produce meta");
    assert!(stored_meta(&cache, "https://example.test/d").is_none());
}

#[tokio::test]
async fn malformed_cache_control_degrades_to_no_cache() {
    let backend = MockBackend::new(vec![Ok(resp_200("body", "max-age=abc"))]);
    let cache = HttpCache::new(backend);

    let (body, policy, meta) = cache.fetch("https://example.test/f").await.unwrap();
    assert_eq!(body, Bytes::from_static(b"body"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert!(stored_meta(&cache, "https://example.test/f").is_none());
}

#[tokio::test]
async fn non_two_hundred_is_not_cached() {
    let backend = MockBackend::new(vec![Ok(BackendResponse {
        status: 404,
        headers: HeaderMap::new(),
        body: Bytes::copy_from_slice(b"missing"),
    })]);
    let cache = HttpCache::new(backend);

    let (body, policy, meta) = cache.fetch("https://example.test/g").await.unwrap();
    assert_eq!(body, Bytes::from_static(b"missing"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert!(stored_meta(&cache, "https://example.test/g").is_none());
}

#[tokio::test]
async fn overflow_max_age_caches_saturated() {
    let backend = MockBackend::new(vec![
        Ok(resp_200("big", "max-age=99999999999999999999999")),
        Ok(resp_200("second", "max-age=1")),
    ]);
    let cache = HttpCache::new(backend);

    let (body, policy, _) = cache.fetch("https://example.test/h").await.unwrap();
    assert_eq!(body, Bytes::from_static(b"big"));
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: u64::MAX });

    let (body2, policy2, meta2) = cache.fetch("https://example.test/h").await.unwrap();
    assert_eq!(body2, Bytes::from_static(b"big"));
    assert_eq!(policy2, CachePolicy::Ttl { ttl_ms: u64::MAX });
    assert!(meta2.is_some());
    assert_eq!(cache.backend.calls(), 1);
}

#[tokio::test]
async fn concurrent_200_stores_keep_meta_and_body_paired() {
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
    let backend = InterleavedBackend {
        steps: Mutex::new(
            vec![
                Step::Gated(release_rx),
                Step::Ready(resp_200_with_etag("body-b", "max-age=600", "\"b\"")),
            ]
            .into(),
        ),
        started: started_tx,
    };
    let cache = std::sync::Arc::new(HttpCache::new(backend));
    let url = "https://example.test/concurrent-200";
    let racing = {
        let cache = std::sync::Arc::clone(&cache);
        tokio::spawn(async move { cache.fetch(url).await })
    };
    assert_eq!(started_rx.recv().await.as_deref(), Some(url));
    let (writer_body, _, writer_meta) = cache.fetch(url).await.unwrap();
    assert_eq!(writer_body, Bytes::from_static(b"body-b"));
    assert_eq!(writer_meta.unwrap().etag.as_deref(), Some("\"b\""));
    release_tx
        .send(resp_200_with_etag("body-a", "max-age=600", "\"a\""))
        .unwrap();
    let (racing_body, _, racing_meta) = racing.await.unwrap().unwrap();
    assert_eq!(racing_body, Bytes::from_static(b"body-a"));
    assert_eq!(racing_meta.unwrap().etag.as_deref(), Some("\"a\""));
    let stored = stored_meta(&cache, url).unwrap();
    let body = stored_body(&cache, url).unwrap();
    let paired = matches!(
        (body.as_ref(), stored.etag.as_deref()),
        (b"body-a", Some("\"a\"")) | (b"body-b", Some("\"b\""))
    );
    assert!(paired, "meta and body must describe one response");
    assert_eq!(body, Bytes::from_static(b"body-a"));
    assert_eq!(stored.etag.as_deref(), Some("\"a\""));
    let (fresh_body, _, fresh_meta) = cache.fetch(url).await.unwrap();
    assert_eq!(fresh_body, Bytes::from_static(b"body-a"));
    assert_eq!(fresh_meta.unwrap().etag.as_deref(), Some("\"a\""));
}
