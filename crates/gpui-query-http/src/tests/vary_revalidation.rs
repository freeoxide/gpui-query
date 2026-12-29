use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use gpui_query::core::CachePolicy;
use http::{HeaderName, HeaderValue};

use super::support::backends::{FetchOnlyBackend, InterleavedBackend, MockBackend, Step};
use super::support::responses::{
    resp_200, resp_200_vary, resp_200_vary_etag, resp_304, resp_304_vary,
};
use super::support::seeding::{
    make_variant, req_from_pairs, req_with_lang, seed_variant, snapshot_al, variant_count,
    variant_for_lang,
};
use crate::cache::{HttpCache, HttpError};

#[tokio::test]
async fn not_modified_with_updated_vary_rekeys_variant() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary_etag(
            "payload",
            "max-age=0",
            "\"v1\"",
            "Accept-Language",
        )),
        Ok(resp_304_vary(
            Some("max-age=600"),
            Some("\"v1\""),
            Some("Accept-Language, X-Mode"),
        )),
        Ok(resp_200_vary(
            "other",
            "max-age=600",
            "Accept-Language, X-Mode",
        )),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-updated-304";
    let matching = req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]);
    cache.fetch_with_headers(url, &matching).await.unwrap();
    let (body, policy, _) = cache.fetch_with_headers(url, &matching).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
    let (body, _, _) = cache.fetch_with_headers(url, &matching).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(cache.backend.calls(), 2);
    let different = req_from_pairs(&[("accept-language", "en"), ("x-mode", "b")]);
    let (body, _, _) = cache.fetch_with_headers(url, &different).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"other"));
    assert_eq!(cache.backend.calls(), 3);
}

#[tokio::test]
async fn not_modified_with_vary_star_serves_once_then_evicts() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary_etag(
            "payload",
            "max-age=0",
            "\"v1\"",
            "Accept-Language",
        )),
        Ok(resp_304_vary(None, None, Some("*"))),
        Ok(resp_304(None, None)),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-star-304";
    cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    let err = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        HttpError::NotModifiedWithoutCachedBody { .. }
    ));
    assert_eq!(cache.backend.calls(), 3);
}

#[tokio::test]
async fn not_modified_with_malformed_vary_serves_once_then_evicts() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary_etag(
            "payload",
            "max-age=0",
            "\"v1\"",
            "Accept-Language",
        )),
        Ok(resp_304_vary(None, None, Some("Bad Token"))),
        Ok(resp_304(None, None)),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-malformed-304";
    cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    let err = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        HttpError::NotModifiedWithoutCachedBody { .. }
    ));
    assert_eq!(cache.backend.calls(), 3);
}

#[tokio::test]
async fn gated_not_modified_does_not_update_vary() {
    let backend = MockBackend::new(vec![
        Ok(resp_304_vary(Some("max-age=abc"), None, Some("X-Mode"))),
        Ok(resp_304_vary(Some("max-age=abc"), None, Some("X-Mode"))),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/gated-vary-304";
    let stored_at = SystemTime::now() - Duration::from_secs(3600);
    seed_variant(
        &cache,
        url,
        make_variant(
            b"payload",
            "\"v1\"",
            Duration::from_secs(60),
            stored_at,
            (
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
            ),
        ),
    );
    let headers = req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]);
    let (body, _, _) = cache.fetch_with_headers(url, &headers).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    let variant = variant_for_lang(&cache, url, "en");
    assert_eq!(variant.meta.stored_at, stored_at);
    assert_eq!(
        variant.vary_fields,
        vec![HeaderName::from_static("accept-language")]
    );
    assert_eq!(variant.snapshot, snapshot_al(Some("en")));
    let (body, _, _) = cache.fetch_with_headers(url, &headers).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn two_variant_interleaved_304_does_not_clobber_concurrent_200() {
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
    let backend = InterleavedBackend {
        steps: Mutex::new(
            vec![
                Step::Gated(release_rx),
                Step::Ready(resp_200_vary_etag(
                    "de-new",
                    "max-age=600",
                    "\"de-v2\"",
                    "Accept-Language",
                )),
            ]
            .into(),
        ),
        started: started_tx,
    };
    let cache = std::sync::Arc::new(HttpCache::new(backend));
    let url = "https://example.test/two-variant-interleave";
    let stale = SystemTime::now() - Duration::from_secs(3600);
    seed_variant(
        &cache,
        url,
        make_variant(
            b"en-old",
            "\"en-v1\"",
            Duration::from_secs(60),
            stale,
            (
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
            ),
        ),
    );
    seed_variant(
        &cache,
        url,
        make_variant(
            b"de-old",
            "\"de-v1\"",
            Duration::from_secs(60),
            stale,
            (
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("de")),
            ),
        ),
    );
    let racing = {
        let cache = std::sync::Arc::clone(&cache);
        tokio::spawn(async move { cache.fetch_with_headers(url, &req_with_lang("en")).await })
    };
    assert_eq!(started_rx.recv().await.as_deref(), Some(url));
    let (writer_body, _, writer_meta) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(writer_body, Bytes::from_static(b"de-new"));
    assert_eq!(writer_meta.unwrap().etag.as_deref(), Some("\"de-v2\""));
    release_tx.send(resp_304(None, None)).unwrap();
    let (racing_body, _, _) = racing.await.unwrap().unwrap();
    assert_eq!(racing_body, Bytes::from_static(b"en-old"));
    let en_variant = variant_for_lang(&cache, url, "en");
    assert_eq!(en_variant.body, Bytes::from_static(b"en-old"));
    assert_eq!(en_variant.meta.etag.as_deref(), Some("\"en-v1\""));
    let de_variant = variant_for_lang(&cache, url, "de");
    assert_eq!(de_variant.body, Bytes::from_static(b"de-new"));
    assert_eq!(de_variant.meta.etag.as_deref(), Some("\"de-v2\""));
    assert_eq!(variant_count(&cache, url), 2);
}

#[tokio::test]
async fn backend_without_header_forwarding_evicts_on_vary_304() {
    let backend = FetchOnlyBackend::new(vec![Ok(resp_304_vary(
        Some("max-age=600"),
        Some("\"v1\""),
        Some("X-Mode"),
    ))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/fetch-only-vary-304";
    seed_variant(
        &cache,
        url,
        make_variant(
            b"payload",
            "\"v1\"",
            Duration::from_secs(60),
            SystemTime::now() - Duration::from_secs(3600),
            (
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
            ),
        ),
    );
    let headers = req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]);
    let (body, policy, meta) = cache.fetch_with_headers(url, &headers).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    assert_eq!(cache.backend.calls(), 1);
}

#[tokio::test]
async fn not_modified_rekey_into_existing_variant_removes_duplicate() {
    let backend = MockBackend::new(vec![Ok(resp_304_vary(
        Some("max-age=600"),
        Some("\"selected\""),
        Some("Accept-Language, X-Mode"),
    ))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/rekey-dedup";
    let stale = SystemTime::now() - Duration::from_secs(3600);
    seed_variant(
        &cache,
        url,
        make_variant(
            b"other",
            "\"other\"",
            Duration::from_secs(60),
            stale,
            (
                vec![
                    HeaderName::from_static("accept-language"),
                    HeaderName::from_static("x-mode"),
                ],
                vec![
                    vec![HeaderValue::from_static("en")],
                    vec![HeaderValue::from_static("a")],
                ],
            ),
        ),
    );
    seed_variant(
        &cache,
        url,
        make_variant(
            b"selected-body",
            "\"selected\"",
            Duration::from_secs(60),
            stale,
            (
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
            ),
        ),
    );
    let headers = req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]);
    let (body, policy, _) = cache.fetch_with_headers(url, &headers).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"selected-body"));
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
    assert_eq!(variant_count(&cache, url), 1);
    let remaining = cache
        .inner
        .lock()
        .unwrap()
        .entries
        .get(url)
        .unwrap()
        .first()
        .unwrap()
        .clone();
    assert_eq!(remaining.body, Bytes::from_static(b"selected-body"));
    assert_eq!(
        remaining.vary_fields,
        vec![
            HeaderName::from_static("accept-language"),
            HeaderName::from_static("x-mode"),
        ]
    );
}

#[tokio::test]
async fn gated_304_with_vary_star_evicts_and_returns_no_cache() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary_etag(
            "payload",
            "max-age=0",
            "\"v1\"",
            "Accept-Language",
        )),
        Ok(resp_304_vary(Some("no-store"), None, Some("*"))),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/gated-vary-star-304";
    cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn empty_vary_on_304_rekeys_to_empty() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary_etag(
            "payload",
            "max-age=0",
            "\"v1\"",
            "Accept-Language",
        )),
        Ok(resp_304_vary(Some("max-age=600"), None, Some(""))),
        Ok(resp_200("unused", "max-age=600")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/empty-vary-304";
    cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    let (body, policy, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
    assert_eq!(cache.backend.calls(), 2);
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(cache.backend.calls(), 2);
    assert_eq!(variant_count(&cache, url), 1);
}
