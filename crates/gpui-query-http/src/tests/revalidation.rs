use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use gpui_query::core::CachePolicy;

use super::support::backends::{InterleavedBackend, MockBackend, RecordingBackend, Step};
use super::support::responses::{resp_200, resp_200_with_etag, resp_304};
use super::support::seeding::{make_variant, seed_entry, seed_variant, stored_meta, variant_count};
use crate::backend::Conditionals;
use crate::cache::{HttpCache, HttpError};

#[tokio::test]
async fn not_modified_returns_cached_body() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_with_etag(
            "payload",
            "max-age=0, stale-while-revalidate=60",
            "\"v1\"",
        )),
        Ok(resp_304(None, Some("\"v1\""))),
    ]);
    let cache = HttpCache::new(backend);

    let (body1, _, _) = cache.fetch("https://example.test/c").await.unwrap();
    assert_eq!(body1, Bytes::from_static(b"payload"));

    let (body2, _, meta2) = cache.fetch("https://example.test/c").await.unwrap();
    assert_eq!(
        body2,
        Bytes::from_static(b"payload"),
        "304 served cached body"
    );
    assert!(meta2.is_some(), "304 still yields cached meta");
}

#[tokio::test]
async fn not_modified_without_cached_body_is_typed_error() {
    let backend = MockBackend::new(vec![Ok(resp_304(None, Some("\"v1\"")))]);
    let cache = HttpCache::new(backend);

    let err = cache.fetch("https://example.test/e").await.unwrap_err();
    assert!(
        matches!(err, HttpError::NotModifiedWithoutCachedBody { .. }),
        "got {err:?}"
    );
}

#[tokio::test]
async fn not_modified_restarts_freshness_window() {
    let backend = MockBackend::new(vec![Ok(resp_304(None, Some("\"v1\"")))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/refresh";
    seed_entry(
        &cache,
        url,
        b"cached",
        Duration::from_secs(60),
        SystemTime::now() - Duration::from_secs(3600),
    );

    let (body, policy, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"cached"));
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 60_000 });
    assert_eq!(
        meta.expect("304 yields meta").etag.as_deref(),
        Some("\"v1\""),
        "304 fields update the stored entry"
    );

    let (body2, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body2, Bytes::from_static(b"cached"));
    assert_eq!(
        cache.backend.calls(),
        1,
        "refreshed entry serves without the network"
    );
}

#[tokio::test]
async fn not_modified_adopts_new_cache_control() {
    let backend = MockBackend::new(vec![Ok(resp_304(Some("max-age=300"), None))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/new-window";
    seed_entry(
        &cache,
        url,
        b"cached",
        Duration::from_secs(60),
        SystemTime::now() - Duration::from_secs(3600),
    );

    let (_, policy, _) = cache.fetch(url).await.unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 300_000 });
    let stored = stored_meta(&cache, url).unwrap();
    assert_eq!(stored.fresh_for, Duration::from_secs(300));
}

#[tokio::test]
async fn not_modified_with_no_store_evicts_and_returns_no_cache() {
    let backend = MockBackend::new(vec![Ok(resp_304(Some("no-store"), None))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/no-resurrect";
    seed_entry(
        &cache,
        url,
        b"cached",
        Duration::from_secs(60),
        SystemTime::now() - Duration::from_secs(3600),
    );

    let (body, policy, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"cached"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
}

#[tokio::test]
async fn not_modified_with_malformed_cache_control_still_serves() {
    let backend = MockBackend::new(vec![Ok(resp_304(Some("max-age=abc"), None))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/malformed-304";
    let stored_at = SystemTime::now() - Duration::from_secs(3600);
    seed_entry(&cache, url, b"cached", Duration::from_secs(60), stored_at);

    let (body, policy, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"cached"));
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 60_000 });
    let stored = stored_meta(&cache, url).unwrap();
    assert_eq!(stored.stored_at, stored_at);
}

#[tokio::test]
async fn not_modified_refresh_does_not_clobber_concurrent_store() {
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
    let backend = InterleavedBackend {
        steps: Mutex::new(
            vec![
                Step::Gated(release_rx),
                Step::Ready(resp_200_with_etag("new", "max-age=600", "\"v2\"")),
            ]
            .into(),
        ),
        started: started_tx,
    };
    let cache = std::sync::Arc::new(HttpCache::new(backend));
    let url = "https://example.test/lost-update";
    seed_entry(
        &cache,
        url,
        b"old",
        Duration::from_secs(60),
        SystemTime::now() - Duration::from_secs(3600),
    );

    let racing = {
        let cache = std::sync::Arc::clone(&cache);
        tokio::spawn(async move { cache.fetch(url).await })
    };
    assert_eq!(
        started_rx.recv().await.as_deref(),
        Some(url),
        "racing fetch must be parked inside the backend before the writer runs"
    );

    let (_, _, writer_meta) = cache.fetch(url).await.unwrap();
    assert_eq!(
        writer_meta.unwrap().etag.as_deref(),
        Some("\"v2\""),
        "writer fetch stores the newer validator first"
    );

    release_tx.send(resp_304(None, None)).unwrap();
    racing.await.unwrap().unwrap();

    let stored = stored_meta(&cache, url).unwrap();
    assert_eq!(
        stored.etag.as_deref(),
        Some("\"v2\""),
        "a late 304 must not roll the entry back to the pre-await clone"
    );
    assert_eq!(stored.fresh_for, Duration::from_secs(600));
}

#[tokio::test]
async fn not_modified_with_lifetime_neutral_cache_control_refreshes() {
    for directive in ["private", "public", "must-revalidate"] {
        let backend = MockBackend::new(vec![Ok(resp_304(Some(directive), Some("\"v1\"")))]);
        let cache = HttpCache::new(backend);
        let url = "https://example.test/lifetime-neutral-304";
        let stored_at = SystemTime::now() - Duration::from_secs(3600);
        seed_entry(&cache, url, b"cached", Duration::from_secs(60), stored_at);
        let (body, policy, meta) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"cached"), "{directive}");
        assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 60_000 }, "{directive}");
        let meta = meta.unwrap();
        assert_eq!(meta.fresh_for, Duration::from_secs(60), "{directive}");
        assert_eq!(meta.etag.as_deref(), Some("\"v1\""), "{directive}");
        assert!(
            meta.stored_at > stored_at + Duration::from_secs(3500),
            "{directive}"
        );
        let (body, _, _) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"cached"), "{directive}");
        assert_eq!(cache.backend.calls(), 1, "{directive}");
    }
}

#[tokio::test]
async fn not_modified_with_no_cache_removes_variant_and_returns_no_cache() {
    let backend = MockBackend::new(vec![Ok(resp_304(Some("no-cache"), None))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/no-cache-304";
    seed_entry(
        &cache,
        url,
        b"cached",
        Duration::from_secs(60),
        SystemTime::now() - Duration::from_secs(3600),
    );
    let (body, policy, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"cached"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
}

#[tokio::test]
async fn not_modified_without_validator_is_error_and_evicts() {
    let backend = RecordingBackend::new(vec![
        Ok(resp_200("payload", "max-age=0")),
        Ok(resp_304(Some("max-age=600"), None)),
        Ok(resp_200_with_etag("next", "max-age=600", "\"v9\"")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/validatorless-304";
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    let err = cache.fetch(url).await.unwrap_err();
    assert!(
        matches!(err, HttpError::NotModifiedWithoutValidator),
        "got {err:?}"
    );
    assert_eq!(variant_count(&cache, url), 0);
    let (body, _, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"next"));
    assert!(meta.is_some());
    assert_eq!(cache.backend.calls(), 3);
    assert_eq!(
        cache.backend.conditionals_seen()[1],
        Conditionals::default()
    );
    assert_eq!(
        cache.backend.conditionals_seen()[2],
        Conditionals::default()
    );
}

#[tokio::test]
async fn not_modified_with_lifetime_neutral_cache_control_keeps_stale_for() {
    for directive in ["private", "public", "must-revalidate"] {
        let backend = MockBackend::new(vec![Ok(resp_304(Some(directive), Some("\"v1\"")))]);
        let cache = HttpCache::new(backend);
        let url = "https://example.test/lifetime-neutral-swr-304";
        let stored_at = SystemTime::now() - Duration::from_secs(3600);
        let mut variant = make_variant(
            b"cached",
            "\"v0\"",
            Duration::from_secs(60),
            stored_at,
            (Vec::new(), Vec::new()),
        );
        variant.meta.stale_for = Duration::from_secs(120);
        seed_variant(&cache, url, variant);
        let (body, policy, meta) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"cached"), "{directive}");
        assert_eq!(
            policy,
            CachePolicy::StaleWhileRevalidate {
                ttl_ms: 60_000,
                stale_ms: 120_000
            },
            "{directive}"
        );
        let meta = meta.unwrap();
        assert_eq!(meta.fresh_for, Duration::from_secs(60), "{directive}");
        assert_eq!(meta.stale_for, Duration::from_secs(120), "{directive}");
        assert_eq!(meta.etag.as_deref(), Some("\"v1\""), "{directive}");
        assert!(
            meta.stored_at > stored_at + Duration::from_secs(3500),
            "{directive}"
        );
        let (body, _, _) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"cached"), "{directive}");
        assert_eq!(cache.backend.calls(), 1, "{directive}");
    }
}
