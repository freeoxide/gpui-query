use std::time::{Duration, SystemTime};

use bytes::Bytes;
use gpui_query::core::CachePolicy;
use http::HeaderValue;

use super::support::backends::{MockBackend, RecordingBackend};
use super::support::responses::{resp_200_with_etag, resp_304};
use super::support::seeding::seed_entry;
use crate::backend::BackendResponse;
use crate::cache::HttpCache;
use crate::cache::freshness::is_fresh;

fn resp_200_dated(
    body: &str,
    cache_control: &str,
    etag: &str,
    date: Option<SystemTime>,
    age: Option<&str>,
) -> BackendResponse {
    let mut resp = resp_200_with_etag(body, cache_control, etag);
    if let Some(date) = date {
        let value = httpdate::fmt_http_date(date);
        resp.headers
            .insert(http::header::DATE, value.parse().unwrap());
    }
    if let Some(age) = age {
        resp.headers.insert(http::header::AGE, age.parse().unwrap());
    }
    resp
}

#[tokio::test]
async fn date_and_age_backdate_stored_at() {
    let start = SystemTime::now();
    let backend = MockBackend::new(vec![Ok(resp_200_dated(
        "payload",
        "max-age=3600",
        "\"v1\"",
        Some(start - Duration::from_secs(3500)),
        Some("3500"),
    ))]);
    let cache = HttpCache::new(backend);
    let (_, policy, meta) = cache.fetch("https://example.test/dated-age").await.unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 3_600_000 });
    let meta = meta.unwrap();
    assert_eq!(meta.fresh_for, Duration::from_secs(3600));
    let expiry = meta.stored_at + meta.fresh_for;
    assert!(
        expiry >= start + Duration::from_secs(10) && expiry <= start + Duration::from_secs(300),
        "expiry {expiry:?} should be about 100s after {start:?}"
    );
}

#[tokio::test]
async fn age_alone_backdates_stored_at() {
    let start = SystemTime::now();
    let backend = MockBackend::new(vec![Ok(resp_200_dated(
        "payload",
        "max-age=3600",
        "\"v1\"",
        None,
        Some("3500"),
    ))]);
    let cache = HttpCache::new(backend);
    let (_, _, meta) = cache.fetch("https://example.test/age-alone").await.unwrap();
    let meta = meta.unwrap();
    let expiry = meta.stored_at + meta.fresh_for;
    assert!(
        expiry >= start + Duration::from_secs(10) && expiry <= start + Duration::from_secs(300),
        "expiry {expiry:?} should be about 100s after {start:?}"
    );
}

#[tokio::test]
async fn invalid_age_is_ignored_but_date_applies() {
    for age in ["-5", "abc", ""] {
        let start = SystemTime::now();
        let backend = MockBackend::new(vec![Ok(resp_200_dated(
            "payload",
            "max-age=3600",
            "\"v1\"",
            Some(start - Duration::from_secs(3500)),
            Some(age),
        ))]);
        let cache = HttpCache::new(backend);
        let (_, _, meta) = cache
            .fetch("https://example.test/invalid-age")
            .await
            .unwrap();
        let meta = meta.unwrap();
        let expiry = meta.stored_at + meta.fresh_for;
        assert!(
            expiry >= start + Duration::from_secs(10) && expiry <= start + Duration::from_secs(300),
            "age {age:?} expiry {expiry:?} should be about 100s after {start:?}"
        );
    }
}

#[tokio::test]
async fn not_modified_with_age_refreshes_with_reduced_lifetime() {
    let start = SystemTime::now();
    let mut resp_304 = resp_304(Some("max-age=3600"), None);
    resp_304
        .headers
        .insert(http::header::AGE, "3500".parse().unwrap());
    let backend = MockBackend::new(vec![Ok(resp_304)]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/age-304";
    seed_entry(
        &cache,
        url,
        b"cached",
        Duration::from_secs(3600),
        start - Duration::from_secs(7200),
    );
    let (body, policy, meta) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"cached"));
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 3_600_000 });
    let meta = meta.unwrap();
    assert_eq!(meta.fresh_for, Duration::from_secs(3600));
    let expiry = meta.stored_at + meta.fresh_for;
    assert!(
        expiry >= start + Duration::from_secs(10) && expiry <= start + Duration::from_secs(300),
        "expiry {expiry:?} should be about 100s after {start:?}"
    );
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"cached"));
    assert_eq!(cache.backend.calls(), 1);
}

#[tokio::test]
async fn age_above_max_age_stores_stale_entry_that_revalidates_with_validator() {
    let backend = RecordingBackend::new(vec![
        Ok(resp_200_dated(
            "payload",
            "max-age=600",
            "\"v1\"",
            None,
            Some("1200"),
        )),
        Ok(resp_304(Some("max-age=600"), None)),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/age-above-max-age";
    let (_, _, meta) = cache.fetch(url).await.unwrap();
    let meta = meta.unwrap();
    assert!(!is_fresh(&meta), "aged entry should already be stale");
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"payload"));
    assert_eq!(cache.backend.calls(), 2);
    assert_eq!(
        cache.backend.conditionals_seen()[1]
            .if_none_match
            .as_deref(),
        Some("\"v1\"")
    );
}

#[tokio::test]
async fn oversized_age_saturates_and_stores_stale_entry() {
    let backend = MockBackend::new(vec![Ok(resp_200_dated(
        "payload",
        "max-age=600",
        "\"v1\"",
        None,
        Some(&"9".repeat(45)),
    ))]);
    let cache = HttpCache::new(backend);
    let (_, _, meta) = cache
        .fetch("https://example.test/age-overflow")
        .await
        .unwrap();
    let meta = meta.unwrap();
    assert_eq!(meta.stored_at, SystemTime::UNIX_EPOCH);
    assert!(!is_fresh(&meta));
}

#[tokio::test]
async fn future_date_does_not_backdate_beyond_response_time() {
    let start = SystemTime::now();
    let backend = MockBackend::new(vec![Ok(resp_200_dated(
        "payload",
        "max-age=600",
        "\"v1\"",
        Some(start + Duration::from_secs(3600)),
        None,
    ))]);
    let cache = HttpCache::new(backend);
    let (_, _, meta) = cache
        .fetch("https://example.test/future-date")
        .await
        .unwrap();
    let meta = meta.unwrap();
    assert!(meta.stored_at >= start - Duration::from_secs(10));
    assert!(meta.stored_at <= start + Duration::from_secs(10));
}

#[tokio::test]
async fn representable_pre_epoch_age_clamps_stored_at_to_epoch() {
    let backend = MockBackend::new(vec![Ok(resp_200_dated(
        "payload",
        "max-age=600",
        "\"v1\"",
        None,
        Some("4000000000"),
    ))]);
    let cache = HttpCache::new(backend);
    let (_, _, meta) = cache
        .fetch("https://example.test/pre-epoch-age")
        .await
        .unwrap();
    let meta = meta.unwrap();
    assert_eq!(meta.stored_at, SystemTime::UNIX_EPOCH);
    assert!(!is_fresh(&meta));
    assert!(serde_json::to_string(&meta).is_ok());
}

#[tokio::test]
async fn malformed_date_is_ignored_and_age_applies() {
    let bad_dates = [
        "not-a-date".parse::<HeaderValue>().unwrap(),
        HeaderValue::from_bytes(&[0xff]).unwrap(),
    ];
    for bad_date in bad_dates {
        let start = SystemTime::now();
        let mut resp = resp_200_with_etag("payload", "max-age=3600", "\"v1\"");
        resp.headers.insert(http::header::DATE, bad_date);
        resp.headers
            .insert(http::header::AGE, "3500".parse().unwrap());
        let backend = MockBackend::new(vec![Ok(resp)]);
        let cache = HttpCache::new(backend);
        let (_, _, meta) = cache
            .fetch("https://example.test/malformed-date")
            .await
            .unwrap();
        let meta = meta.unwrap();
        let expiry = meta.stored_at + meta.fresh_for;
        assert!(
            expiry >= start + Duration::from_secs(10) && expiry <= start + Duration::from_secs(300),
            "expiry {expiry:?} should be about 100s after {start:?}"
        );
    }
}
