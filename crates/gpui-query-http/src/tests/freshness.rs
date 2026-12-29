use std::time::{Duration, SystemTime};

use gpui_query::core::CachePolicy;

use crate::CacheMeta;
use crate::cache::freshness::is_fresh;
use crate::cache::freshness::policy_from_meta;

#[test]
fn zero_fresh_for_is_never_fresh_even_with_future_stored_at() {
    let meta = CacheMeta {
        etag: None,
        last_modified: None,
        stored_at: SystemTime::now() + Duration::from_secs(3600),
        fresh_for: Duration::ZERO,
        stale_for: Duration::ZERO,
    };
    assert!(!is_fresh(&meta));
}

#[test]
fn overflowing_freshness_window_is_fresh() {
    let meta = CacheMeta {
        etag: None,
        last_modified: None,
        stored_at: SystemTime::now(),
        fresh_for: Duration::MAX,
        stale_for: Duration::ZERO,
    };
    assert!(is_fresh(&meta));
}

#[test]
fn policy_from_meta_saturates_beyond_u64_millis() {
    let meta = CacheMeta {
        etag: None,
        last_modified: None,
        stored_at: SystemTime::UNIX_EPOCH,
        fresh_for: Duration::from_secs(u64::MAX),
        stale_for: Duration::ZERO,
    };
    assert_eq!(
        policy_from_meta(&meta),
        CachePolicy::Ttl { ttl_ms: u64::MAX }
    );
    let meta = CacheMeta {
        fresh_for: Duration::from_secs(1),
        stale_for: Duration::from_secs(u64::MAX),
        ..meta
    };
    assert_eq!(
        policy_from_meta(&meta),
        CachePolicy::StaleWhileRevalidate {
            ttl_ms: 1_000,
            stale_ms: u64::MAX
        }
    );
}
