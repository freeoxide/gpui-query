//! HTTP cache-header helpers for [`gpui_query`]: turn server cache headers
//! into a [`CachePolicy`] ("server wins") and layer an in-memory [`HttpCache`]
//! over any [`HttpBackend`]. Core-only dependency, any async runtime.

#![deny(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

use std::time::Duration;

use gpui_query::core::CachePolicy;
use http::HeaderMap;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod backend;
pub mod cache;
#[cfg(feature = "reqwest")]
#[cfg_attr(docsrs, doc(cfg(feature = "reqwest")))]
pub mod reqwest_backend;

pub use backend::{BackendResponse, Conditionals, HttpBackend, MaybeSend};
pub use cache::{HttpCache, HttpError};
#[cfg(feature = "reqwest")]
#[cfg_attr(docsrs, doc(cfg(feature = "reqwest")))]
pub use reqwest_backend::ReqwestBackend;

#[cfg(test)]
mod tests;

/// Cache metadata from a response, serializable (epoch-based) so a
/// persistence layer can rehydrate validators for cheap `304` refetches.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheMeta {
    /// Sent as `If-None-Match` on revalidation.
    pub etag: Option<String>,
    /// Sent as `If-Modified-Since` on revalidation.
    pub last_modified: Option<String>,
    /// Response time minus the response's age on arrival; freshness is measured from here.
    pub stored_at: std::time::SystemTime,
    /// Freshness window, from the policy's TTL.
    pub fresh_for: Duration,
    /// SWR window: how long a stale entry may serve while revalidating.
    pub stale_for: Duration,
}

/// Errors parsing cache headers into a [`CachePolicy`].
#[derive(Debug, Error)]
pub enum ParseError {
    /// `max-age` (or `s-maxage`) had a non-integer value.
    #[error("invalid max-age value: {0}")]
    InvalidMaxAge(String),
    /// `stale-while-revalidate` had a non-integer value.
    #[error("invalid stale-while-revalidate value: {0}")]
    InvalidStaleWhileRevalidate(String),
}

/// Derives a [`CachePolicy`] from response `Cache-Control` headers ("server
/// wins"): `no-store`/`no-cache` from any position wins (RFC 9111 §5.2.2),
/// otherwise the first `max-age` (`s-maxage` as private-cache fallback,
/// §5.2.2.10) with `stale-while-revalidate` if present; duplicates keep the
/// first occurrence (§4.2.1), over-large delta-seconds saturate (§1.2.2),
/// malformed values error as [`ParseError`].
///
/// # Examples
///
/// ```no_run
/// # use gpui_query_http::cache_policy_from_headers;
/// # use gpui_query::core::{CachePolicy, Fetched};
/// # fn handle(response_headers: &http::HeaderMap, data: String) {
/// let policy = cache_policy_from_headers(response_headers)
///     .unwrap_or(CachePolicy::NoCache);
/// let fetched = Fetched::with_policy(data, policy);
/// # }
/// ```
pub fn cache_policy_from_headers(headers: &HeaderMap) -> Result<CachePolicy, ParseError> {
    if cache_control_forbids_reuse(headers) {
        return Ok(CachePolicy::NoCache);
    }
    // Option<Result>: first occurrence wins; errors surface only after the scan.
    let mut s_maxage: Option<Result<u64, ParseError>> = None;
    let mut max_age: Option<Result<u64, ParseError>> = None;
    let mut swr: Option<Result<u64, ParseError>> = None;

    for value in &headers.get_all(http::header::CACHE_CONTROL) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for directive in split_cache_directives(raw) {
            let directive = directive.trim();
            if directive.is_empty() {
                continue;
            }
            let (name, val) = match directive.split_once('=') {
                Some((n, v)) => (n.trim(), Some(v.trim().trim_matches('"'))),
                None => (directive, None),
            };
            let is_swr = name.eq_ignore_ascii_case("stale-while-revalidate");
            let slot = if is_swr {
                Some(&mut swr)
            } else if name.eq_ignore_ascii_case("s-maxage") {
                Some(&mut s_maxage)
            } else if name.eq_ignore_ascii_case("max-age") {
                Some(&mut max_age)
            } else {
                None
            };
            if let Some(slot) = slot
                && slot.is_none()
                && let Some(v) = val
            {
                *slot = Some(parse_secs(is_swr, v));
            }
        }
    }

    let s_maxage_secs = s_maxage.transpose()?;
    let max_age_secs = max_age.transpose()?;
    let swr_secs = swr.transpose()?;

    match (max_age_secs.or(s_maxage_secs), swr_secs) {
        (Some(secs), Some(stale)) => Ok(CachePolicy::StaleWhileRevalidate {
            ttl_ms: secs.saturating_mul(1000),
            stale_ms: stale.saturating_mul(1000),
        }),
        (Some(secs), None) => Ok(CachePolicy::Ttl {
            ttl_ms: secs.saturating_mul(1000),
        }),
        (None, _) => Ok(CachePolicy::NoCache),
    }
}

pub(crate) fn cache_control_forbids_reuse(headers: &HeaderMap) -> bool {
    for value in &headers.get_all(http::header::CACHE_CONTROL) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for directive in split_cache_directives(raw) {
            let directive = directive.trim();
            if directive.is_empty() {
                continue;
            }
            let name = match directive.split_once('=') {
                Some((n, _)) => n.trim(),
                None => directive,
            };
            if name.eq_ignore_ascii_case("no-store") || name.eq_ignore_ascii_case("no-cache") {
                return true;
            }
        }
    }
    false
}

// Splits a `Cache-Control` value on commas outside quoted-strings, so a
// quoted argument containing `,` cannot smuggle in extra directives.
fn split_cache_directives(raw: &str) -> impl Iterator<Item = &str> {
    let mut pos = 0;
    std::iter::from_fn(move || {
        if pos > raw.len() {
            return None;
        }
        let bytes = raw.as_bytes();
        let start = pos;
        let mut end = bytes.len();
        let mut quoted = false;
        let mut i = start;
        while i < bytes.len() {
            match bytes[i] {
                // Skip the character after a backslash inside a quoted-string.
                b'\\' if quoted => i += 1,
                b'"' => quoted = !quoted,
                b',' if !quoted => {
                    end = i;
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        pos = if end < bytes.len() {
            end + 1
        } else {
            bytes.len() + 1
        };
        Some(&raw[start..end])
    })
}

// Errors echo attacker-controlled header bytes; bound them like core's sanitizer.
const ERROR_VALUE_MAX_BYTES: usize = 512;

fn parse_secs(is_stale: bool, raw: &str) -> Result<u64, ParseError> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(match raw.parse::<u128>() {
            Ok(n) => n.min(u64::MAX as u128) as u64,
            // Longer than u128: still all digits, still saturate.
            Err(_) => u64::MAX,
        });
    }
    let value = if raw.len() <= ERROR_VALUE_MAX_BYTES {
        raw.to_string()
    } else {
        let mut cut = ERROR_VALUE_MAX_BYTES;
        while !raw.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}...[truncated]", &raw[..cut])
    };
    Err(if is_stale {
        ParseError::InvalidStaleWhileRevalidate(value)
    } else {
        ParseError::InvalidMaxAge(value)
    })
}

#[cfg(all(doctest, feature = "reqwest"))]
mod readme_doctests {
    #[doc = include_str!("../README.md")]
    struct Readme;
}
