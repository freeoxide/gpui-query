use std::time::{Duration, SystemTime};

use bytes::Bytes;
use gpui_query::core::CachePolicy;

use super::support::backends::{GeneratingBackend, MockBackend};
use super::support::responses::{resp_200, resp_200_vary, resp_304};
use super::support::seeding::{req_with_lang, seed_entry, stored_body, variant_count};
use crate::cache::HttpCache;

#[tokio::test]
async fn eviction_evicts_least_recently_used_entry() {
    let cache = HttpCache::new(GeneratingBackend::new()).with_max_entries(Some(2));
    let a = "https://example.test/evict-a";
    let b = "https://example.test/evict-b";
    let c = "https://example.test/evict-c";
    cache.fetch(a).await.unwrap();
    cache.fetch(b).await.unwrap();
    cache.fetch(c).await.unwrap();
    cache.fetch(b).await.unwrap();
    cache.fetch(a).await.unwrap();
    cache.fetch(b).await.unwrap();
    cache.fetch(a).await.unwrap();
    cache.fetch(c).await.unwrap();
    assert_eq!(cache.backend.count(a), 2);
    assert_eq!(cache.backend.count(b), 1);
    assert_eq!(cache.backend.count(c), 2);
}

#[tokio::test]
async fn fresh_hit_touch_keeps_entry_alive() {
    let cache = HttpCache::new(GeneratingBackend::new()).with_max_entries(Some(2));
    let a = "https://example.test/touch-a";
    let b = "https://example.test/touch-b";
    let c = "https://example.test/touch-c";
    cache.fetch(a).await.unwrap();
    cache.fetch(b).await.unwrap();
    cache.fetch(a).await.unwrap();
    cache.fetch(c).await.unwrap();
    cache.fetch(a).await.unwrap();
    cache.fetch(b).await.unwrap();
    assert_eq!(cache.backend.count(a), 1);
    assert_eq!(cache.backend.count(b), 2);
    assert_eq!(cache.backend.count(c), 1);
}

#[tokio::test]
async fn replace_in_place_at_cap_does_not_evict() {
    let backend = MockBackend::new(vec![
        Ok(resp_200("a1", "max-age=0")),
        Ok(resp_200("b1", "max-age=600")),
        Ok(resp_200("a2", "max-age=0")),
    ]);
    let cache = HttpCache::new(backend).with_max_entries(Some(2));
    let a = "https://example.test/replace-a";
    let b = "https://example.test/replace-b";
    let (body_a1, _, _) = cache.fetch(a).await.unwrap();
    assert_eq!(body_a1, Bytes::from_static(b"a1"));
    cache.fetch(b).await.unwrap();
    let (body_a2, _, _) = cache.fetch(a).await.unwrap();
    assert_eq!(body_a2, Bytes::from_static(b"a2"));
    let (body_b2, _, _) = cache.fetch(b).await.unwrap();
    assert_eq!(body_b2, Bytes::from_static(b"b1"));
    assert_eq!(cache.backend.calls(), 3);
    assert_eq!(variant_count(&cache, a), 1);
    assert_eq!(variant_count(&cache, b), 1);
}

#[tokio::test]
async fn zero_max_entries_stores_nothing() {
    let backend = MockBackend::new(vec![
        Ok(resp_200("first", "max-age=600")),
        Ok(resp_200("second", "max-age=600")),
    ]);
    let cache = HttpCache::new(backend).with_max_entries(Some(0));
    let url = "https://example.test/zero-entries";
    let (body, policy, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"first"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    let (body2, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body2, Bytes::from_static(b"second"));
    assert_eq!(cache.backend.calls(), 2);
    assert_eq!(variant_count(&cache, url), 0);
}

#[tokio::test]
async fn none_max_entries_is_unlimited() {
    let cache = HttpCache::new(GeneratingBackend::new()).with_max_entries(None);
    for i in 0..1001 {
        let url = format!("https://example.test/unlimited-{i}");
        cache.fetch(&url).await.unwrap();
    }
    let first = "https://example.test/unlimited-0";
    cache.fetch(first).await.unwrap();
    assert_eq!(cache.backend.calls(), 1001);
    assert_eq!(cache.backend.count(first), 1);
}

#[tokio::test]
async fn default_max_entries_evicts_after_a_thousand_variants() {
    let cache = HttpCache::new(GeneratingBackend::new());
    for i in 0..1001 {
        let url = format!("https://example.test/default-cap-{i}");
        cache.fetch(&url).await.unwrap();
    }
    let first = "https://example.test/default-cap-0";
    cache.fetch(first).await.unwrap();
    assert_eq!(cache.backend.count(first), 2);
    assert_eq!(cache.backend.calls(), 1002);
}

#[tokio::test]
async fn variant_count_toward_cap_spans_one_url() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary("en-1", "max-age=600", "Accept-Language")),
        Ok(resp_200_vary("de-1", "max-age=600", "Accept-Language")),
        Ok(resp_200_vary("fr-1", "max-age=600", "Accept-Language")),
        Ok(resp_200_vary("de-2", "max-age=600", "Accept-Language")),
    ]);
    let cache = HttpCache::new(backend).with_max_entries(Some(2));
    let url = "https://example.test/variant-cap";
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"en-1"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"de-1"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"en-1"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("fr"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"fr-1"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"en-1"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"de-2"));
    assert_eq!(cache.backend.calls(), 4);
    assert_eq!(variant_count(&cache, url), 2);
}

#[tokio::test]
async fn gated_304_touch_keeps_variant_alive() {
    let backend = MockBackend::new(vec![
        Ok(resp_304(Some("max-age=abc"), None)),
        Ok(resp_200("c-body", "max-age=600")),
        Ok(resp_304(Some("max-age=abc"), None)),
    ]);
    let cache = HttpCache::new(backend).with_max_entries(Some(2));
    let a = "https://example.test/gated-touch-a";
    let b = "https://example.test/gated-touch-b";
    let c = "https://example.test/gated-touch-c";
    let stale = SystemTime::now() - Duration::from_secs(3600);
    seed_entry(&cache, a, b"a-body", Duration::from_secs(60), stale);
    seed_entry(&cache, b, b"b-body", Duration::from_secs(60), stale);
    let (body, _, _) = cache.fetch(a).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"a-body"));
    cache.fetch(c).await.unwrap();
    let (body, _, _) = cache.fetch(a).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"a-body"));
    assert_eq!(cache.backend.calls(), 3);
    assert!(stored_body(&cache, b).is_none());
}

#[tokio::test]
async fn with_max_entries_evicts_excess_immediately() {
    let cache = HttpCache::new(GeneratingBackend::new()).with_max_entries(Some(3));
    let a = "https://example.test/cap-shrink-a";
    let b = "https://example.test/cap-shrink-b";
    let c = "https://example.test/cap-shrink-c";
    cache.fetch(a).await.unwrap();
    cache.fetch(b).await.unwrap();
    cache.fetch(c).await.unwrap();
    let cache = cache.with_max_entries(Some(1));
    cache.fetch(c).await.unwrap();
    assert_eq!(cache.backend.count(c), 1);
    cache.fetch(a).await.unwrap();
    assert_eq!(cache.backend.count(a), 2);
}
