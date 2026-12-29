use std::time::{Duration, SystemTime};

use gpui_query::core::CachePolicy;
use http::HeaderMap;

use crate::{CacheMeta, cache_policy_from_headers};

pub(super) fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

pub(super) fn fresh_for_from_policy(policy: CachePolicy) -> Duration {
    Duration::from_millis(policy.ttl_ms().unwrap_or(0))
}

pub(super) fn stale_for_from_policy(policy: CachePolicy) -> Duration {
    Duration::from_millis(policy.stale_ms().unwrap_or(0))
}

pub(crate) fn policy_from_meta(meta: &CacheMeta) -> CachePolicy {
    let ttl_ms = u64::try_from(meta.fresh_for.as_millis()).unwrap_or(u64::MAX);
    let stale_ms = u64::try_from(meta.stale_for.as_millis()).unwrap_or(u64::MAX);
    if stale_ms > 0 {
        CachePolicy::StaleWhileRevalidate { ttl_ms, stale_ms }
    } else if ttl_ms > 0 {
        CachePolicy::Ttl { ttl_ms }
    } else {
        CachePolicy::NoCache
    }
}

fn age_value(headers: &HeaderMap) -> Duration {
    let Some(value) = headers.get(http::header::AGE) else {
        return Duration::ZERO;
    };
    let Ok(raw) = value.to_str() else {
        return Duration::ZERO;
    };
    let raw = raw.trim();
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Duration::ZERO;
    }
    match raw.parse::<u128>() {
        Ok(n) => Duration::from_secs(n.min(u64::MAX as u128) as u64),
        Err(_) => Duration::from_secs(u64::MAX),
    }
}

pub(super) fn current_age(
    headers: &HeaderMap,
    request_time: SystemTime,
    response_time: SystemTime,
) -> Duration {
    let response_delay = response_time
        .duration_since(request_time)
        .unwrap_or(Duration::ZERO);
    let apparent_age = headers
        .get(http::header::DATE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| httpdate::parse_http_date(value).ok())
        .map_or(Duration::ZERO, |date| {
            response_time.duration_since(date).unwrap_or(Duration::ZERO)
        });
    apparent_age.max(age_value(headers).saturating_add(response_delay))
}

pub(super) fn backdated_stored_at(response_time: SystemTime, age: Duration) -> SystemTime {
    response_time
        .checked_sub(age)
        .unwrap_or(SystemTime::UNIX_EPOCH)
        .max(SystemTime::UNIX_EPOCH)
}

pub(super) enum RefreshOutcome {
    Refresh(CacheMeta),
    Forbidding,
    Gated,
}

// RFC 9111 §4.3.4: a `304` updates stored fields and restarts freshness. A
// malformed `Cache-Control` gates the refresh; `no-store`/`no-cache` forbid reuse.
pub(super) fn refresh_outcome(
    headers: &HeaderMap,
    old: &CacheMeta,
    request_time: SystemTime,
    response_time: SystemTime,
) -> RefreshOutcome {
    let policy = if headers.contains_key(http::header::CACHE_CONTROL) {
        if crate::cache_control_forbids_reuse(headers) {
            return RefreshOutcome::Forbidding;
        }
        match cache_policy_from_headers(headers) {
            Ok(p) if p != CachePolicy::NoCache => Some(p),
            Ok(_) => None,
            Err(_) => return RefreshOutcome::Gated,
        }
    } else {
        None
    };
    RefreshOutcome::Refresh(CacheMeta {
        etag: header_str(headers, "etag").or_else(|| old.etag.clone()),
        last_modified: header_str(headers, "last-modified").or_else(|| old.last_modified.clone()),
        stored_at: backdated_stored_at(
            response_time,
            current_age(headers, request_time, response_time),
        ),
        fresh_for: policy.map_or(old.fresh_for, fresh_for_from_policy),
        stale_for: policy.map_or(old.stale_for, stale_for_from_policy),
    })
}

// checked_add: an extreme serde-hydrated stored_at must not panic.
pub(crate) fn is_fresh(meta: &CacheMeta) -> bool {
    if meta.fresh_for.is_zero() {
        return false;
    }
    meta.stored_at
        .checked_add(meta.fresh_for)
        .is_none_or(|t| t > SystemTime::now())
}
