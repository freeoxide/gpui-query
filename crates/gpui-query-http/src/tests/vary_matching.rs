use std::time::{Duration, SystemTime};

use bytes::Bytes;
use gpui_query::core::CachePolicy;
use http::{HeaderMap, HeaderName, HeaderValue};

use super::support::backends::{FetchOnlyBackend, MockBackend, RecordingBackend};
use super::support::responses::{resp_200, resp_200_vary, resp_200_vary_etag, resp_304};
use super::support::seeding::{
    make_variant, req_from_pairs, req_with_lang, req_with_langs, seed_variant, snapshot_al,
    variant_count, variant_for_lang,
};
use crate::cache::{HttpCache, HttpError};

#[tokio::test]
async fn vary_accept_language_separates_variants() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary("english", "max-age=600", "Accept-Language")),
        Ok(resp_200_vary("deutsch", "max-age=600", "Accept-Language")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-lang";
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"english"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"deutsch"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"english"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"deutsch"));
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn vary_name_case_whitespace_and_duplicates_match() {
    let backend = MockBackend::new(vec![Ok(resp_200_vary(
        "english",
        "max-age=600",
        "ACCEPT-LANGUAGE , accept-language",
    ))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-case";
    cache
        .fetch_with_headers(url, &req_from_pairs(&[("accept-language", "en")]))
        .await
        .unwrap();
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"english"));
    assert_eq!(cache.backend.calls(), 1);
    assert_eq!(variant_count(&cache, url), 1);
    let variant = variant_for_lang(&cache, url, "en");
    assert_eq!(variant.vary_fields.len(), 1);
}

#[tokio::test]
async fn vary_star_is_not_stored() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary("first", "max-age=600", "Accept-Language, *")),
        Ok(resp_200_vary("second", "max-age=600", "Accept-Language")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-star";
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"first"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    let (body, _, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"second"));
    assert!(meta.is_some());
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"second"));
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn absent_and_present_empty_selecting_headers_differ() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary("absent", "max-age=600", "Accept-Language")),
        Ok(resp_200_vary(
            "present-empty",
            "max-age=600",
            "Accept-Language",
        )),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-empty";
    let (body, _, _) = cache
        .fetch_with_headers(url, &HeaderMap::new())
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"absent"));
    let empty_present = req_from_pairs(&[("accept-language", "")]);
    let (body, _, _) = cache.fetch_with_headers(url, &empty_present).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"present-empty"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &HeaderMap::new())
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"absent"));
    let (body, _, _) = cache.fetch_with_headers(url, &empty_present).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"present-empty"));
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn multi_value_and_non_ascii_selecting_headers_match_exactly() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary(
            "first",
            "max-age=600",
            "X-Test, Accept-Language",
        )),
        Ok(resp_200_vary(
            "second",
            "max-age=600",
            "X-Test, Accept-Language",
        )),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-exact";
    let first_headers = |test_byte: u8| {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("en"),
        );
        headers.append(
            http::header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("en-US"),
        );
        headers.insert(
            "x-test".parse::<HeaderName>().unwrap(),
            HeaderValue::from_bytes(&[0xff, test_byte]).unwrap(),
        );
        headers
    };
    let (body, _, _) = cache
        .fetch_with_headers(url, &first_headers(b'A'))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"first"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &first_headers(b'A'))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"first"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &first_headers(b'B'))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"second"));
    let (body, _, _) = cache
        .fetch_with_headers(url, &first_headers(b'A'))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"first"));
    assert_eq!(cache.backend.calls(), 2);
}

async fn assert_values_select_separate_variants(url: &str, stored: &[&str], requested: &[&str]) {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary("stored", "max-age=600", "Accept-Language")),
        Ok(resp_200_vary("requested", "max-age=600", "Accept-Language")),
    ]);
    let cache = HttpCache::new(backend);
    for (values, expected) in [
        (stored, "stored"),
        (requested, "requested"),
        (stored, "stored"),
        (requested, "requested"),
    ] {
        let (body, _, _) = cache
            .fetch_with_headers(url, &req_with_langs(values))
            .await
            .unwrap();
        assert_eq!(body, expected.as_bytes());
    }
    assert_eq!(cache.backend.calls(), 2);
    assert_eq!(variant_count(&cache, url), 2);
}

#[tokio::test]
async fn repeated_selecting_header_values_in_another_order_differ() {
    assert_values_select_separate_variants(
        "https://example.test/vary-order",
        &["en", "de"],
        &["de", "en"],
    )
    .await;
}

#[tokio::test]
async fn request_with_a_prefix_of_the_stored_selecting_values_differs() {
    assert_values_select_separate_variants(
        "https://example.test/vary-prefix",
        &["en", "de"],
        &["en"],
    )
    .await;
}

#[tokio::test]
async fn request_with_a_superset_of_the_stored_selecting_values_differs() {
    assert_values_select_separate_variants(
        "https://example.test/vary-superset",
        &["en"],
        &["en", "de"],
    )
    .await;
}

#[tokio::test]
async fn stale_variant_revalidates_with_its_own_etag() {
    let backend = RecordingBackend::new(vec![
        Ok(resp_200_vary_etag(
            "en-body",
            "max-age=0",
            "\"en-v1\"",
            "Accept-Language",
        )),
        Ok(resp_200_vary_etag(
            "de-body",
            "max-age=0",
            "\"de-v1\"",
            "Accept-Language",
        )),
        Ok(resp_304(None, Some("\"en-v1\""))),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/stale-variant-etag";
    cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"en-body"));
    let seen = cache.backend.conditionals_seen();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[2].if_none_match.as_deref(), Some("\"en-v1\""));
    assert_eq!(cache.backend.calls(), 3);
    let forwarded = cache.backend.headers_seen();
    assert_eq!(
        forwarded[2].get(http::header::ACCEPT_LANGUAGE).unwrap(),
        &HeaderValue::from_static("en")
    );
}

#[tokio::test]
async fn not_modified_without_matching_variant_is_typed_error() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary("english", "max-age=0", "Accept-Language")),
        Ok(resp_304(None, None)),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/no-matching-variant";
    cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    let err = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        HttpError::NotModifiedWithoutCachedBody { .. }
    ));
    assert_eq!(variant_count(&cache, url), 1);
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn legacy_fetch_without_headers_still_hits_vary_entry() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary("legacy", "max-age=600", "Accept-Language")),
        Ok(resp_200_vary("unused", "max-age=600", "Accept-Language")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/legacy-vary";
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"legacy"));
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"legacy"));
    assert_eq!(cache.backend.calls(), 1);
    let variant = cache
        .inner
        .lock()
        .unwrap()
        .entries
        .get(url)
        .unwrap()
        .first()
        .unwrap()
        .clone();
    assert_eq!(variant.snapshot, snapshot_al(None));
}

#[tokio::test]
async fn malformed_vary_on_200_fails_safe_without_storing() {
    let backend = MockBackend::new(vec![
        Ok(resp_200_vary("first", "max-age=600", "Bad Token")),
        Ok(resp_200_vary("second", "max-age=600", "Accept-Language")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/malformed-vary-200";
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"first"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    let (body, _, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"second"));
    assert!(meta.is_some());
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"second"));
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn non_ascii_vary_on_200_fails_safe_without_storing() {
    let mut raw = resp_200("raw", "max-age=600");
    raw.headers.insert(
        http::header::VARY,
        HeaderValue::from_bytes(&[0xff]).unwrap(),
    );
    let backend = MockBackend::new(vec![
        Ok(raw),
        Ok(resp_200_vary("second", "max-age=600", "Accept-Language")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/non-ascii-vary";
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"raw"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"second"));
    assert_eq!(cache.backend.calls(), 2);
}

#[tokio::test]
async fn two_separate_vary_header_lines_combine() {
    let mut first = resp_200("vary-two-lines", "max-age=600");
    first
        .headers
        .append(http::header::VARY, "Accept-Language".parse().unwrap());
    first
        .headers
        .append(http::header::VARY, "X-Mode".parse().unwrap());
    let backend = MockBackend::new(vec![
        Ok(first),
        Ok(resp_200_vary(
            "other",
            "max-age=600",
            "Accept-Language, X-Mode",
        )),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/vary-two-lines";
    let matching = req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]);
    let (body, _, _) = cache.fetch_with_headers(url, &matching).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"vary-two-lines"));
    let (body, _, _) = cache.fetch_with_headers(url, &matching).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"vary-two-lines"));
    assert_eq!(cache.backend.calls(), 1);
    let different = req_from_pairs(&[("accept-language", "en"), ("x-mode", "b")]);
    let (body, _, _) = cache.fetch_with_headers(url, &different).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"other"));
    assert_eq!(cache.backend.calls(), 2);
    assert_eq!(variant_count(&cache, url), 2);
}

#[tokio::test]
async fn empty_vary_on_200_stores_as_unvarianted() {
    let mut resp = resp_200("empty-vary", "max-age=600");
    resp.headers
        .insert(http::header::VARY, HeaderValue::from_static(""));
    let backend = MockBackend::new(vec![Ok(resp), Ok(resp_200("unused", "max-age=600"))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/empty-vary-200";
    let (body, _, meta) = cache
        .fetch_with_headers(url, &req_with_lang("en"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"empty-vary"));
    assert!(meta.is_some());
    let (body, _, _) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"empty-vary"));
    assert_eq!(cache.backend.calls(), 1);
    assert_eq!(variant_count(&cache, url), 1);
}

#[tokio::test]
async fn most_recent_matching_variant_revalidates_not_older_fresh() {
    let backend = MockBackend::new(vec![Ok(resp_304(None, Some("\"newer\"")))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/most-recent-variant";
    let now = SystemTime::now();
    seed_variant(
        &cache,
        url,
        make_variant(
            b"older-fresh",
            "\"older\"",
            Duration::from_secs(3600),
            now - Duration::from_secs(100),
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
            b"newer-stale",
            "\"newer\"",
            Duration::from_secs(10),
            now - Duration::from_secs(50),
            (
                vec![HeaderName::from_static("x-mode")],
                vec![vec![HeaderValue::from_static("a")]],
            ),
        ),
    );
    let headers = req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]);
    let (body, _, _) = cache.fetch_with_headers(url, &headers).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"newer-stale"));
    assert_eq!(cache.backend.calls(), 1);
    assert_eq!(variant_count(&cache, url), 2);
}

#[tokio::test]
async fn selection_prefers_stored_seq_over_stored_at() {
    let backend = MockBackend::new(vec![Ok(resp_304(None, Some("\"b\"")))]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/seq-selection";
    let now = SystemTime::now();
    seed_variant(
        &cache,
        url,
        make_variant(
            b"older-seq",
            "\"a\"",
            Duration::from_secs(10),
            now - Duration::from_secs(50),
            (Vec::new(), Vec::new()),
        ),
    );
    seed_variant(
        &cache,
        url,
        make_variant(
            b"newer-seq",
            "\"b\"",
            Duration::from_secs(10),
            now - Duration::from_secs(3600),
            (Vec::new(), Vec::new()),
        ),
    );
    let (body, _, _) = cache.fetch(url).await.unwrap();
    assert_eq!(body, Bytes::from_static(b"newer-seq"));
    assert_eq!(cache.backend.calls(), 1);
}

#[tokio::test]
async fn backend_without_header_forwarding_does_not_store_vary_variant() {
    let backend = FetchOnlyBackend::new(vec![
        Ok(resp_200_vary("deutsch", "max-age=600", "Accept-Language")),
        Ok(resp_200_vary("second", "max-age=600", "Accept-Language")),
    ]);
    let cache = HttpCache::new(backend);
    let url = "https://example.test/fetch-only-vary";
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"deutsch"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(variant_count(&cache, url), 0);
    let (body, policy, meta) = cache
        .fetch_with_headers(url, &req_with_lang("de"))
        .await
        .unwrap();
    assert_eq!(body, Bytes::from_static(b"second"));
    assert_eq!(policy, CachePolicy::NoCache);
    assert!(meta.is_none());
    assert_eq!(cache.backend.calls(), 2);
    assert_eq!(variant_count(&cache, url), 0);
}
