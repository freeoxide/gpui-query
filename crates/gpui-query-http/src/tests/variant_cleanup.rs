use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use gpui_query::core::CachePolicy;
use http::HeaderName;

use super::support::backends::{InterleavedBackend, MockBackend, RecordingBackend, Step};
use super::support::responses::{resp_200, resp_200_vary, resp_200_vary_etag, resp_200_with_etag};
use super::support::seeding::{
    make_variant, req_from_pairs, req_with_lang, seed_entry, seed_variant, snapshot_al,
    stored_body, stored_meta, variant_count,
};
use crate::backend::Conditionals;
use crate::cache::HttpCache;

#[tokio::test]
async fn stale_variant_removed_when_revalidation_returns_no_store() {
    let backend = RecordingBackend::new(vec![
        Ok(resp_200("new-body", "no-store")),
        Ok(resp_200_with_etag("third", "max-age=600", "\"v3\"")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/no-store-revalidation";
    seed_entry(
        &cache,
        url,
        b"stale",
        Duration::from_secs(60),
        SystemTime::now() - Duration::from_secs(3600),
    );
    let (body, policy, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"new-body"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"third"));
    assert_eq!(cache.backend.calls(), 2);
    let seen = cache.backend.conditionals_seen();
    assert_eq!(seen[1], Conditionals::default());
}

#[tokio::test]
async fn vary_star_revalidation_removes_every_variant_for_url() {
    let backend = MockBackend::new(vec![Ok(resp_200_vary("star-body", "max-age=600", "*"))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-star-revalidation";
    let stale = SystemTime::now() - Duration::from_secs(3600);
    for (body, lang) in [(b"en-body" as &[u8], "en"), (b"de-body", "de")] {
        seed_variant(
            &cache,
            url,
            make_variant(
                body,
                "\"v1\"",
                Duration::from_secs(60),
                stale,
                (
                    vec![HeaderName::from_static("accept-language")],
                    snapshot_al(Some(lang)),
                ),
            ),
        );
    }
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"star-body"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
}

#[tokio::test]
async fn malformed_vary_revalidation_removes_every_variant_for_url() {
    let backend = MockBackend::new(vec![Ok(resp_200_vary(
        "bad-vary",
        "max-age=600",
        "Bad Token",
    ))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/malformed-vary-revalidation";
    let stale = SystemTime::now() - Duration::from_secs(3600);
    for (body, lang) in [(b"en-body" as &[u8], "en"), (b"de-body", "de")] {
        seed_variant(
            &cache,
            url,
            make_variant(
                body,
                "\"v1\"",
                Duration::from_secs(60),
                stale,
                (
                    vec![HeaderName::from_static("accept-language")],
                    snapshot_al(Some(lang)),
                ),
            ),
        );
    }
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"bad-vary"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
}

#[tokio::test]
async fn stale_variant_removed_when_revalidation_body_is_over_cap() {
    let backend = RecordingBackend::new(vec![
        Ok(resp_200("too-long-body", "max-age=600")),
        Ok(resp_200_with_etag("ok", "max-age=600", "\"v2\"")),
    ]);
    let cache = HttpCache::new(backend).with_max_body_bytes(Some(4));
    let url = "https://example.test/oversize-revalidation";
    seed_entry(
        &cache,
        url,
        b"stale",
        Duration::from_secs(60),
        SystemTime::now() - Duration::from_secs(3600),
    );
    let (body, policy, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"too-long-body"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"ok"));
    assert_eq!(cache.backend.calls(), 2);
    assert_eq!(
        cache.backend.conditionals_seen()[1],
        Conditionals::default()
    );
}

#[tokio::test]
async fn stored_200_with_new_selecting_fields_removes_old_variant() {
    let backend = RecordingBackend::new(vec![
        Ok(resp_200_vary_etag(
            "new-fields",
            "max-age=600",
            "\"v2\"",
            "X-Mode",
        )),
        Ok(resp_200_vary_etag(
            "x-mode-b",
            "max-age=600",
            "\"v3\"",
            "X-Mode",
        )),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/changed-selecting-fields";
    seed_variant(
        &cache,
        url,
        make_variant(
            b"old-fields",
            "\"v1\"",
            Duration::from_secs(60),
            SystemTime::now() - Duration::from_secs(3600),
            (
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
            ),
        ),
    );
    let first = req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]);
    let (body, _, meta) = cache.fetch_with_headers(url, &first).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"new-fields"));
    assert!(meta.is_some());
    assert_eq!(variant_count(&cache, url), 1);
    let second = req_from_pairs(&[("accept-language", "en"), ("x-mode", "b")]);
    let (body, _, _) = cache.fetch_with_headers(url, &second).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"x-mode-b"));
    assert_eq!(cache.backend.calls(), 2);
    assert_eq!(
        cache.backend.conditionals_seen()[1],
        Conditionals::default()
    );
}

#[tokio::test]
async fn concurrent_variant_survives_no_store_revalidation_cleanup() {
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
    let backend = InterleavedBackend {
        steps: Mutex::new(
            vec![
                Step::Gated(release_rx),
                Step::Ready(resp_200_vary_etag(
                    "writer",
                    "max-age=600",
                    "\"v2\"",
                    "Accept-Language, X-Mode",
                )),
            ]
            .into(),
        ),
        started: started_tx,
    };
    let cache = std::sync::Arc::new(HttpCache::new(backend));
    let url = "https://example.test/concurrent-survives";
    seed_variant(
        &cache,
        url,
        make_variant(
            b"stale",
            "\"v1\"",
            Duration::from_secs(60),
            SystemTime::now() - Duration::from_secs(3600),
            (
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
            ),
        ),
    );
    let racing = {
        let cache = std::sync::Arc::clone(&cache);
        tokio::spawn(async move {
            cache
                .fetch_with_headers(
                    url,
                    &req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]),
                )
                .await
        })
    };
    assert_eq!(started_rx.recv().await.as_deref(), Some(url));
    let writer_headers = req_from_pairs(&[("accept-language", "en"), ("x-mode", "b")]);
    let (body, _, _) = cache
        .fetch_with_headers(url, &writer_headers)
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"writer"));
    release_tx.send(resp_200("racing", "no-store")).unwrap();
    let (body, policy, meta) = racing.await.unwrap().unwrap();
    assert_eq!(body, Bytes::from_static(b"racing"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 1);
    {
        let inner = cache.inner.lock().unwrap();
        let variant = &inner.entries.get(url).unwrap()[0];
        assert_eq!(variant.body, Bytes::from_static(b"writer"));
        assert_eq!(variant.meta.etag.as_deref(), Some("\"v2\""));
    }
    let (body, _, _) = cache
        .fetch_with_headers(url, &writer_headers)
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"writer"));
    assert_eq!(cache.backend.steps.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn concurrent_replacement_with_same_selecting_fields_survives_no_store_cleanup() {
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
    let backend = InterleavedBackend {
        steps: Mutex::new(
            vec![
                Step::Gated(release_rx),
                Step::Ready(resp_200_with_etag("writer", "max-age=600", "\"v2\"")),
            ]
            .into(),
        ),
        started: started_tx,
    };
    let cache = std::sync::Arc::new(HttpCache::new(backend));
    let url = "https://example.test/concurrent-same-fields";
    seed_entry(
        &cache,
        url,
        b"stale",
        Duration::from_secs(60),
        SystemTime::now() - Duration::from_secs(3600),
    );
    let racing = {
        let cache = std::sync::Arc::clone(&cache);
        tokio::spawn(async move { cache.fetch(url).await })
    };
    assert_eq!(started_rx.recv().await.as_deref(), Some(url));
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"writer"));
    release_tx.send(resp_200("racing", "no-store")).unwrap();
    let (body, policy, meta) = racing.await.unwrap().unwrap();
    assert_eq!(body, Bytes::from_static(b"racing"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 1);
    assert_eq!(
        stored_body(&cache, url),
        Some(Bytes::from_static(b"writer"))
    );
    assert_eq!(
        stored_meta(&cache, url).unwrap().etag.as_deref(),
        Some("\"v2\"")
    );
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"writer"));
    assert_eq!(cache.backend.steps.lock().unwrap().len(), 0);
}
