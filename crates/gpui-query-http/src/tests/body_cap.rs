use bytes::Bytes;
use gpui_query::core::CachePolicy;

use super::support::backends::MockBackend;
use super::support::responses::resp_200;
use super::support::seeding::variant_count;
use crate::cache::HttpCache;

#[tokio::test]
async fn oversize_body_returns_body_without_storing_or_evicting() {
    let backend = MockBackend::new(vec![
        Ok(resp_200("keep", "max-age=600")),
        Ok(resp_200("too-long-body", "max-age=600")),
    ]);
    let cache = HttpCache::new(backend).with_max_body_bytes(Some(4));
    let keep = "https://example.test/oversize-keep";
    let other = "https://example.test/oversize-other";
    cache.fetch(keep).await.unwrap();
    let (body, policy, meta) = cache.fetch(other).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"too-long-body"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, other), 0);
    let (body, _, _) = cache.fetch(keep).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"keep"));
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn body_at_cap_is_stored() {
    let backend = MockBackend::new(vec![
        Ok(resp_200("12345", "max-age=600")),
        Ok(resp_200("unused", "max-age=600")),
    ]);
    let cache = HttpCache::new(backend).with_max_body_bytes(Some(5));
    let url = "https://example.test/at-cap";
    let (_, _, meta) = cache.fetch(url).await.unwrap();
    assert!(meta.is_some());
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"12345"));
    assert_eq!(cache.backend.calls(), 1);
}

#[tokio::test]
async fn zero_body_cap_stores_only_empty_bodies() {
    let backend = MockBackend::new(vec![
        Ok(resp_200("", "max-age=600")),
        Ok(resp_200("x", "max-age=600")),
        Ok(resp_200("y", "max-age=600")),
    ]);
    let cache = HttpCache::new(backend).with_max_body_bytes(Some(0));
    let empty_url = "https://example.test/empty-at-zero-cap";
    let (body, _, meta) = cache.fetch(empty_url).await.unwrap();
    assert_eq!(body, Bytes::new());
    assert!(meta.is_some());
    let (body, _, _) = cache.fetch(empty_url).await.unwrap();
    assert_eq!(body, Bytes::new());
    let other = "https://example.test/nonempty-at-zero-cap";
    let (body, policy, meta) = cache.fetch(other).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"x"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    let (body, _, _) = cache.fetch(other).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"y"));
    assert_eq!(cache.backend.calls(), 3);
}

#[tokio::test]
async fn none_body_cap_is_unlimited() {
    let big = "x".repeat(8 * 1024 * 1024 + 1);
    let backend = MockBackend::new(vec![
        Ok(resp_200(&big, "max-age=600")),
        Ok(resp_200("unused", "max-age=600")),
    ]);
    let cache = HttpCache::new(backend).with_max_body_bytes(None);
    let url = "https://example.test/unlimited-body";
    let (body, _, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body.len(), big.len());
    assert!(meta.is_some());
    let (body2, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body2.len(), big.len());
    assert_eq!(cache.backend.calls(), 1);
}

#[tokio::test]
async fn default_body_cap_declines_bodies_over_eight_mib() {
    let big = "x".repeat(8 * 1024 * 1024 + 1);
    let backend = MockBackend::new(vec![
        Ok(resp_200(&big, "max-age=600")),
        Ok(resp_200(&big, "max-age=600")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/default-body-cap";
    let (body, policy, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body.len(), big.len());
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    cache.fetch(url).await.unwrap();
    assert_eq!(cache.backend.calls(), 2);
}
