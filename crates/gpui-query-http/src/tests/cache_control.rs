use std::time::Duration;

use gpui_query::core::CachePolicy;
use http::HeaderMap;

use crate::{CacheMeta, ERROR_VALUE_MAX_BYTES, ParseError, cache_policy_from_headers, parse_secs};

fn cc(value: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(http::header::CACHE_CONTROL, value.parse().unwrap());
    h
}

#[test]
fn max_age_yields_ttl() {
    let policy = cache_policy_from_headers(&cc("max-age=600")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
}

#[test]
fn max_age_and_swr_yields_swr() {
    let policy = cache_policy_from_headers(&cc("max-age=600, stale-while-revalidate=120")).unwrap();
    assert_eq!(
        policy,
        CachePolicy::StaleWhileRevalidate {
            ttl_ms: 600_000,
            stale_ms: 120_000
        }
    );
}

#[test]
fn max_age_wins_over_s_maxage() {
    let policy = cache_policy_from_headers(&cc("max-age=10, s-maxage=30")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 10_000 });
}

#[test]
fn s_maxage_alone_sets_ttl() {
    let policy = cache_policy_from_headers(&cc("s-maxage=30")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 30_000 });
}

#[test]
fn no_store_wins_over_s_maxage() {
    assert_eq!(
        cache_policy_from_headers(&cc("s-maxage=30, no-store")).unwrap(),
        CachePolicy::NoCache
    );
}

#[test]
fn no_store_yields_no_cache() {
    assert_eq!(
        cache_policy_from_headers(&cc("no-store")).unwrap(),
        CachePolicy::NoCache
    );
}

#[test]
fn no_cache_directive_yields_no_cache() {
    assert_eq!(
        cache_policy_from_headers(&cc("no-cache")).unwrap(),
        CachePolicy::NoCache
    );
}

#[test]
fn no_store_short_circuits_before_parsing_later_directives() {
    let policy = cache_policy_from_headers(&cc("no-store, max-age=abc")).unwrap();
    assert_eq!(policy, CachePolicy::NoCache);
}

#[test]
fn no_store_wins_even_after_malformed_value() {
    let policy = cache_policy_from_headers(&cc("max-age=abc, no-store")).unwrap();
    assert_eq!(policy, CachePolicy::NoCache);
}

#[test]
fn no_cache_control_yields_no_cache() {
    let policy = cache_policy_from_headers(&HeaderMap::new()).unwrap();
    assert_eq!(policy, CachePolicy::NoCache);
}

#[test]
fn quoted_value_is_accepted() {
    let policy = cache_policy_from_headers(&cc("max-age=\"600\"")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
}

#[test]
fn directive_names_are_case_insensitive() {
    let policy = cache_policy_from_headers(&cc("Max-Age=60")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 60_000 });
}

#[test]
fn whitespace_around_equals_is_tolerated() {
    let policy = cache_policy_from_headers(&cc("max-age = 120")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 120_000 });
}

#[test]
fn other_directives_are_ignored() {
    let policy = cache_policy_from_headers(&cc("public, max-age=5")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 5_000 });
}

#[test]
fn quoted_comma_cannot_smuggle_directives() {
    let policy = cache_policy_from_headers(&cc("private=\"a, max-age=86400\"")).unwrap();
    assert_eq!(policy, CachePolicy::NoCache);
}

#[test]
fn multiple_cache_control_headers_combine() {
    let mut h = HeaderMap::new();
    h.insert(http::header::CACHE_CONTROL, "max-age=10".parse().unwrap());
    h.append(
        http::header::CACHE_CONTROL,
        "stale-while-revalidate=20".parse().unwrap(),
    );
    let policy = cache_policy_from_headers(&h).unwrap();
    assert_eq!(
        policy,
        CachePolicy::StaleWhileRevalidate {
            ttl_ms: 10_000,
            stale_ms: 20_000
        }
    );
}

#[test]
fn duplicate_directives_keep_first_occurrence() {
    let policy = cache_policy_from_headers(&cc("max-age=600, max-age=86400")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
}

#[test]
fn digit_overflow_saturates_instead_of_erroring() {
    let policy = cache_policy_from_headers(&cc("max-age=99999999999999999999999")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: u64::MAX });
}

#[test]
fn bare_max_age_without_value_is_ignored() {
    assert_eq!(
        cache_policy_from_headers(&cc("max-age")).unwrap(),
        CachePolicy::NoCache
    );
}

#[test]
fn invalid_max_age_is_typed_error() {
    let err = cache_policy_from_headers(&cc("max-age=abc")).unwrap_err();
    assert!(matches!(err, ParseError::InvalidMaxAge(_)));
    assert!(err.to_string().contains("max-age"));
}

#[test]
fn invalid_swr_is_typed_error() {
    let err =
        cache_policy_from_headers(&cc("max-age=10, stale-while-revalidate=oops")).unwrap_err();
    assert!(matches!(err, ParseError::InvalidStaleWhileRevalidate(_)));
}

#[test]
fn no_cache_with_field_argument_is_no_cache() {
    assert_eq!(
        cache_policy_from_headers(&cc("no-cache=\"Set-Cookie\"")).unwrap(),
        CachePolicy::NoCache
    );
}

#[test]
fn quoted_argument_cannot_smuggle_no_store() {
    let policy = cache_policy_from_headers(&cc("private=\"no-store\", max-age=600")).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
}

#[test]
fn empty_max_age_value_is_typed_error() {
    let err = cache_policy_from_headers(&cc("max-age=")).unwrap_err();
    assert!(matches!(err, ParseError::InvalidMaxAge(s) if s.is_empty()));
}

#[test]
fn max_age_overflow_beyond_u128_saturates() {
    let policy = cache_policy_from_headers(&cc(&format!("max-age={}", "9".repeat(45)))).unwrap();
    assert_eq!(policy, CachePolicy::Ttl { ttl_ms: u64::MAX });
}

#[test]
fn swr_overflow_beyond_u128_saturates() {
    let policy = cache_policy_from_headers(&cc(&format!(
        "max-age=10, stale-while-revalidate={}",
        "9".repeat(45)
    )))
    .unwrap();
    assert_eq!(
        policy,
        CachePolicy::StaleWhileRevalidate {
            ttl_ms: 10_000,
            stale_ms: u64::MAX
        }
    );
}

#[test]
fn invalid_value_is_truncated_in_error_text() {
    let err = cache_policy_from_headers(&cc(&format!("max-age={}", "x".repeat(600)))).unwrap_err();
    let text = err.to_string();
    assert!(
        text.ends_with("...[truncated]"),
        "unbounded error text: {} bytes",
        text.len()
    );
    assert!(
        text.len()
            <= "invalid max-age value: ".len() + ERROR_VALUE_MAX_BYTES + "...[truncated]".len()
    );
}

#[test]
fn invalid_value_truncation_lands_on_char_boundary() {
    let raw = format!("{}{}", "x".repeat(511), "é".repeat(60));
    let err = parse_secs(false, &raw).unwrap_err();
    assert!(err.to_string().ends_with("...[truncated]"));
}

#[test]
fn multibyte_invalid_value_truncation_stays_under_cap() {
    let raw = format!("{}é", "x".repeat(511));
    let err = parse_secs(false, &raw).unwrap_err();
    let text = err.to_string();
    assert!(text.ends_with("...[truncated]"));
    assert!(
        text.len()
            <= "invalid max-age value: ".len() + ERROR_VALUE_MAX_BYTES + "...[truncated]".len()
    );
}

#[test]
fn cache_meta_serde_roundtrip() {
    let meta = CacheMeta {
        etag: Some("\"abc\"".to_string()),
        last_modified: None,
        stored_at: std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        fresh_for: Duration::from_secs(60),
        stale_for: Duration::from_secs(120),
    };
    let json = serde_json::to_string(&meta).unwrap();
    let back: CacheMeta = serde_json::from_str(&json).unwrap();
    assert_eq!(back.etag, meta.etag);
    assert_eq!(back.last_modified, meta.last_modified);
    assert_eq!(back.fresh_for, meta.fresh_for);
    assert_eq!(back.stale_for, meta.stale_for);
    assert_eq!(back.stored_at, meta.stored_at);
}
