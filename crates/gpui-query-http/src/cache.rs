//! The URL-keyed HTTP cache, [`HttpCache`]: fresh entries skip the network,
//! stale entries revalidate with `If-None-Match` / `If-Modified-Since`, and a
//! `304` re-serves the cached body.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use gpui_query::core::CachePolicy;
use http::{HeaderMap, HeaderName, HeaderValue};
use thiserror::Error;

use crate::backend::{BackendResponse, Conditionals, HttpBackend};
use crate::{CacheMeta, ParseError, cache_policy_from_headers};

/// Errors raised by [`HttpCache`] fetches.
#[derive(Debug, Error)]
pub enum HttpError {
    /// The backend request failed; the source is kept for cause chains.
    #[error("backend request failed")]
    Backend {
        /// The underlying backend error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },
    /// Unparseable cache headers; [`HttpCache::fetch`] degrades them to
    /// [`CachePolicy::NoCache`], so only direct parser callers see this.
    #[error(transparent)]
    InvalidPolicy(#[from] ParseError),
    /// `304 Not Modified` arrived with no cached body to fall back on.
    #[error("received 304 without a cached body for {url:?}")]
    NotModifiedWithoutCachedBody {
        /// The URL that produced the spurious `304`.
        url: String,
    },
    /// `304 Not Modified` arrived for a request that sent no validator.
    #[error("received 304 without sending a validator")]
    NotModifiedWithoutValidator,
    /// A cache mutex was poisoned (fails the request instead of panicking).
    #[error("cache mutex poisoned")]
    Poisoned,
}

const DEFAULT_MAX_ENTRIES: usize = 1_000;
const DEFAULT_MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
struct Variant {
    meta: CacheMeta,
    body: Bytes,
    last_used: u64,
    stored_seq: u64,
    vary_fields: Vec<HeaderName>,
    snapshot: Vec<Vec<HeaderValue>>,
}

#[derive(Clone)]
struct SelectedVariant {
    meta: CacheMeta,
    body: Bytes,
    stored_seq: u64,
    vary_fields: Vec<HeaderName>,
    snapshot: Vec<Vec<HeaderValue>>,
}

struct Inner {
    entries: HashMap<String, Vec<Variant>>,
    seq: u64,
}

impl Inner {
    fn total_variants(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }

    fn evict_oldest(&mut self) -> bool {
        let mut oldest: Option<(&String, usize, u64)> = None;
        for (url, variants) in &self.entries {
            for (index, variant) in variants.iter().enumerate() {
                if oldest
                    .as_ref()
                    .is_none_or(|(_, _, last_used)| variant.last_used < *last_used)
                {
                    oldest = Some((url, index, variant.last_used));
                }
            }
        }
        let Some((url, index, _)) = oldest else {
            return false;
        };
        let url = url.clone();
        let emptied = if let Some(variants) = self.entries.get_mut(&url) {
            variants.remove(index);
            variants.is_empty()
        } else {
            false
        };
        if emptied {
            self.entries.remove(&url);
        }
        true
    }
}

enum VaryParse {
    Absent,
    Star,
    Malformed,
    Fields(Vec<HeaderName>),
}

/// A URL-keyed cache over a [`HttpBackend`]: exact-string keys (no
/// normalization), `Vary` variants with LRU eviction and a per-body size
/// cap, mutexes never held across `.await`.
pub struct HttpCache<B: HttpBackend> {
    backend: B,
    inner: Mutex<Inner>,
    max_entries: Option<usize>,
    max_body_bytes: Option<usize>,
}

impl<B: HttpBackend> HttpCache<B> {
    /// Creates an empty cache over `backend`, retaining at most 1,000
    /// variants of at most 8 MiB each by default.
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                seq: 0,
            }),
            max_entries: Some(DEFAULT_MAX_ENTRIES),
            max_body_bytes: Some(DEFAULT_MAX_BODY_BYTES),
        }
    }

    /// Caps the total number of stored variants across all URLs, evicting
    /// the least recently used variant on a new insert at the cap.
    /// `None` is unlimited and `Some(0)` stores nothing. The default is
    /// `Some(1000)`.
    pub fn with_max_entries(mut self, max_entries: Option<usize>) -> Self {
        self.max_entries = max_entries;
        if let Some(cap) = max_entries
            && let Ok(mut inner) = self.inner.lock()
        {
            let mut total = inner.total_variants();
            while total > cap {
                if !inner.evict_oldest() {
                    break;
                }
                total = total.saturating_sub(1);
            }
        }
        self
    }

    /// Caps the size of a body retained in the cache. A larger body is
    /// still returned to the caller, with [`CachePolicy::NoCache`] and no
    /// metadata, and nothing is stored for it. `None` is unlimited. The
    /// default is `Some(8 MiB)`. The cap bounds retention only, not the
    /// buffering a backend does while downloading, so an empty body fits
    /// `Some(0)`.
    pub fn with_max_body_bytes(mut self, max_body_bytes: Option<usize>) -> Self {
        self.max_body_bytes = max_body_bytes;
        self
    }

    /// Fetches `url` with no request headers: a fresh entry skips the
    /// network, a stale one revalidates. Returns `(body, policy, meta)`:
    /// only a cacheable `200` stores and yields `meta`, a `304` re-serves
    /// the cached body and refreshes the stored entry unless its own
    /// `Cache-Control` blocks caching or a concurrent fetch replaced the
    /// entry, and everything else (including a body over the size cap and
    /// a `Vary: *` or malformed `Vary` response) is
    /// [`CachePolicy::NoCache`] with `None`. A `304` to a request that
    /// sent no validator, when a cached variant was selected, is
    /// `HttpError::NotModifiedWithoutValidator` and evicts that variant.
    pub async fn fetch(
        &self,
        url: &str,
    ) -> Result<(Bytes, CachePolicy, Option<CacheMeta>), HttpError> {
        self.fetch_with_headers(url, &HeaderMap::new()).await
    }

    /// Fetches `url`, using `request_headers` to select a `Vary` variant
    /// and forwarding them to the backend. A stored variant matches when
    /// its selecting header values equal the ones in `request_headers`
    /// exactly, where an absent header differs from a present empty one.
    /// See [`fetch`](Self::fetch) for the return value contract. A `304`
    /// to a request that sent no validator, when a cached variant was
    /// selected, is an error and evicts that variant.
    pub async fn fetch_with_headers(
        &self,
        url: &str,
        request_headers: &HeaderMap,
    ) -> Result<(Bytes, CachePolicy, Option<CacheMeta>), HttpError> {
        let mut selected: Option<SelectedVariant> = None;
        {
            let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
            inner.seq = inner.seq.saturating_add(1);
            let seq = inner.seq;
            if let Some(variants) = inner.entries.get_mut(url) {
                let mut best: Option<usize> = None;
                for (index, variant) in variants.iter().enumerate() {
                    if !variant_matches(variant, request_headers) {
                        continue;
                    }
                    if best.is_none_or(|best_index| {
                        (variant.stored_seq, variant.meta.stored_at)
                            > (
                                variants[best_index].stored_seq,
                                variants[best_index].meta.stored_at,
                            )
                    }) {
                        best = Some(index);
                    }
                }
                if let Some(index) = best {
                    if is_fresh(&variants[index].meta) {
                        variants[index].last_used = seq;
                        let variant = &variants[index];
                        return Ok((
                            variant.body.clone(),
                            policy_from_meta(&variant.meta),
                            Some(variant.meta.clone()),
                        ));
                    }
                    let variant = &variants[index];
                    selected = Some(SelectedVariant {
                        meta: variant.meta.clone(),
                        body: variant.body.clone(),
                        stored_seq: variant.stored_seq,
                        vary_fields: variant.vary_fields.clone(),
                        snapshot: variant.snapshot.clone(),
                    });
                }
            }
        }

        let conditionals = Conditionals::from_meta(selected.as_ref().map(|s| &s.meta));
        let sent_no_validator =
            conditionals.if_none_match.is_none() && conditionals.if_modified_since.is_none();
        let request_time = SystemTime::now();
        let resp = self
            .backend
            .fetch_with_headers(url, conditionals, request_headers)
            .await
            .map_err(|e| HttpError::Backend {
                source: Box::new(e),
            })?;
        let response_time = SystemTime::now();

        if resp.status == 304 {
            let Some(selected_variant) = selected else {
                return Err(HttpError::NotModifiedWithoutCachedBody {
                    url: url.to_string(),
                });
            };
            if sent_no_validator {
                let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
                remove_selected(&mut inner, url, &selected_variant);
                return Err(HttpError::NotModifiedWithoutValidator);
            }
            let vary = parse_vary(&resp.headers);
            // `Vary: *` or malformed `Vary` on a `304` evicts even when `Cache-Control` gates the refresh:
            // matching safety outranks freshness bookkeeping.
            if matches!(vary, VaryParse::Star | VaryParse::Malformed) {
                let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
                remove_selected(&mut inner, url, &selected_variant);
                return Ok((selected_variant.body.clone(), CachePolicy::NoCache, None));
            }
            let new_meta = match refresh_outcome(
                &resp.headers,
                &selected_variant.meta,
                request_time,
                response_time,
            ) {
                RefreshOutcome::Forbidding => {
                    let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
                    remove_selected(&mut inner, url, &selected_variant);
                    return Ok((selected_variant.body.clone(), CachePolicy::NoCache, None));
                }
                RefreshOutcome::Gated => {
                    let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
                    inner.seq = inner.seq.saturating_add(1);
                    let seq = inner.seq;
                    if let Some(variant) = find_variant_mut(&mut inner, url, &selected_variant) {
                        variant.last_used = seq;
                    }
                    return Ok((
                        selected_variant.body.clone(),
                        policy_from_meta(&selected_variant.meta),
                        Some(selected_variant.meta.clone()),
                    ));
                }
                RefreshOutcome::Refresh(new_meta) => new_meta,
            };
            let new_snapshot = match &vary {
                VaryParse::Fields(fields) => Some(snapshot_from(request_headers, fields)),
                _ => None,
            };
            if !self.backend.forwards_request_headers()
                && !request_headers.is_empty()
                && matches!(&vary, VaryParse::Fields(fields) if !fields.is_empty())
            {
                let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
                remove_selected(&mut inner, url, &selected_variant);
                return Ok((selected_variant.body.clone(), CachePolicy::NoCache, None));
            }
            {
                let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
                inner.seq = inner.seq.saturating_add(1);
                let seq = inner.seq;
                if let Some(variants) = inner.entries.get_mut(url)
                    && let Some(found) = variants
                        .iter()
                        .position(|v| same_variant(v, &selected_variant))
                {
                    let mut pos = found;
                    if let (VaryParse::Fields(fields), Some(snapshot)) = (&vary, &new_snapshot) {
                        let mut i = variants.len();
                        while i > 0 {
                            i -= 1;
                            if i != pos
                                && variants[i].vary_fields == *fields
                                && variants[i].snapshot == *snapshot
                            {
                                variants.remove(i);
                                if i < pos {
                                    pos -= 1;
                                }
                            }
                        }
                    }
                    let variant = &mut variants[pos];
                    variant.meta = new_meta.clone();
                    if let VaryParse::Fields(fields) = vary {
                        variant.vary_fields = fields;
                        variant.snapshot = new_snapshot.unwrap_or_default();
                    }
                    variant.last_used = seq;
                    variant.stored_seq = seq;
                    return Ok((
                        selected_variant.body.clone(),
                        policy_from_meta(&new_meta),
                        Some(new_meta),
                    ));
                }
            }
            return Ok((
                selected_variant.body.clone(),
                policy_from_meta(&selected_variant.meta),
                Some(selected_variant.meta.clone()),
            ));
        }

        if resp.status == 200 {
            return self.store_fresh(
                url,
                request_headers,
                resp,
                selected.as_ref(),
                request_time,
                response_time,
            );
        }

        Ok((resp.body, CachePolicy::NoCache, None))
    }

    fn store_fresh(
        &self,
        url: &str,
        request_headers: &HeaderMap,
        resp: BackendResponse,
        selected: Option<&SelectedVariant>,
        request_time: SystemTime,
        response_time: SystemTime,
    ) -> Result<(Bytes, CachePolicy, Option<CacheMeta>), HttpError> {
        let BackendResponse { headers, body, .. } = resp;
        let vary_fields = match parse_vary(&headers) {
            VaryParse::Absent => Vec::new(),
            VaryParse::Fields(fields) => fields,
            VaryParse::Star | VaryParse::Malformed => {
                let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
                inner.entries.remove(url);
                return Ok((body, CachePolicy::NoCache, None));
            }
        };
        let remove_selected_variant =
            |body: Bytes| -> Result<(Bytes, CachePolicy, Option<CacheMeta>), HttpError> {
                if let Some(selected) = selected {
                    let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
                    remove_selected(&mut inner, url, selected);
                }
                Ok((body, CachePolicy::NoCache, None))
            };
        let Ok(policy) = cache_policy_from_headers(&headers) else {
            return remove_selected_variant(body);
        };

        if policy == CachePolicy::NoCache {
            return remove_selected_variant(body);
        }

        if !self.backend.forwards_request_headers()
            && !request_headers.is_empty()
            && !vary_fields.is_empty()
        {
            return remove_selected_variant(body);
        }

        if let Some(cap) = self.max_body_bytes
            && body.len() > cap
        {
            return remove_selected_variant(body);
        }

        if self.max_entries == Some(0) {
            return remove_selected_variant(body);
        }

        let meta = CacheMeta {
            etag: header_str(&headers, "etag"),
            last_modified: header_str(&headers, "last-modified"),
            stored_at: backdated_stored_at(
                response_time,
                current_age(&headers, request_time, response_time),
            ),
            fresh_for: fresh_for_from_policy(policy),
            stale_for: stale_for_from_policy(policy),
        };
        let snapshot = snapshot_from(request_headers, &vary_fields);
        let selected_differs = selected.is_some_and(|selected| {
            selected.vary_fields != vary_fields || selected.snapshot != snapshot
        });

        {
            let mut inner = self.inner.lock().map_err(|_| HttpError::Poisoned)?;
            inner.seq = inner.seq.saturating_add(1);
            let seq = inner.seq;
            let mut replaced = false;
            if let Some(variants) = inner.entries.get_mut(url)
                && let Some(variant) = variants
                    .iter_mut()
                    .find(|v| v.vary_fields == vary_fields && v.snapshot == snapshot)
            {
                variant.meta = meta.clone();
                variant.body = body.clone();
                variant.last_used = seq;
                variant.stored_seq = seq;
                replaced = true;
            }
            if !replaced {
                if let Some(cap) = self.max_entries {
                    let mut total = inner.total_variants();
                    while total >= cap {
                        if !inner.evict_oldest() {
                            break;
                        }
                        total = total.saturating_sub(1);
                    }
                }
                inner
                    .entries
                    .entry(url.to_string())
                    .or_default()
                    .push(Variant {
                        meta: meta.clone(),
                        body: body.clone(),
                        last_used: seq,
                        stored_seq: seq,
                        vary_fields,
                        snapshot,
                    });
            }
            if selected_differs && let Some(selected) = selected {
                remove_selected(&mut inner, url, selected);
            }
        }

        Ok((body, policy, Some(meta)))
    }
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn fresh_for_from_policy(policy: CachePolicy) -> Duration {
    Duration::from_millis(policy.ttl_ms().unwrap_or(0))
}

fn stale_for_from_policy(policy: CachePolicy) -> Duration {
    Duration::from_millis(policy.stale_ms().unwrap_or(0))
}

fn same_meta(a: &CacheMeta, b: &CacheMeta) -> bool {
    a.etag == b.etag
        && a.last_modified == b.last_modified
        && a.stored_at == b.stored_at
        && a.fresh_for == b.fresh_for
        && a.stale_for == b.stale_for
}

fn policy_from_meta(meta: &CacheMeta) -> CachePolicy {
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

fn current_age(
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

fn backdated_stored_at(response_time: SystemTime, age: Duration) -> SystemTime {
    response_time
        .checked_sub(age)
        .unwrap_or(SystemTime::UNIX_EPOCH)
        .max(SystemTime::UNIX_EPOCH)
}

enum RefreshOutcome {
    Refresh(CacheMeta),
    Forbidding,
    Gated,
}

// RFC 9111 §4.3.4: a `304` updates stored fields and restarts freshness. A
// malformed `Cache-Control` gates the refresh; `no-store`/`no-cache` forbid reuse.
fn refresh_outcome(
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
fn is_fresh(meta: &CacheMeta) -> bool {
    if meta.fresh_for.is_zero() {
        return false;
    }
    meta.stored_at
        .checked_add(meta.fresh_for)
        .is_none_or(|t| t > SystemTime::now())
}

fn parse_vary(headers: &HeaderMap) -> VaryParse {
    let mut fields = Vec::new();
    let mut seen = false;
    for value in headers.get_all(http::header::VARY).iter() {
        seen = true;
        if value.as_bytes().iter().any(|b| !b.is_ascii()) {
            return VaryParse::Malformed;
        }
        let Ok(raw) = std::str::from_utf8(value.as_bytes()) else {
            return VaryParse::Malformed;
        };
        for token in raw.split(',') {
            let token = token.trim_matches(|c: char| c.is_ascii_whitespace());
            if token.is_empty() {
                continue;
            }
            if token == "*" {
                return VaryParse::Star;
            }
            let Ok(name) = HeaderName::from_bytes(token.as_bytes()) else {
                return VaryParse::Malformed;
            };
            fields.push(name);
        }
    }
    if !seen {
        return VaryParse::Absent;
    }
    fields.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    fields.dedup();
    VaryParse::Fields(fields)
}

fn request_values(headers: &HeaderMap, name: &HeaderName) -> Vec<HeaderValue> {
    headers.get_all(name).iter().cloned().collect()
}

fn snapshot_from(headers: &HeaderMap, fields: &[HeaderName]) -> Vec<Vec<HeaderValue>> {
    fields
        .iter()
        .map(|name| request_values(headers, name))
        .collect()
}

fn variant_matches(variant: &Variant, request_headers: &HeaderMap) -> bool {
    variant
        .vary_fields
        .iter()
        .zip(&variant.snapshot)
        .all(|(name, stored)| request_values(request_headers, name) == *stored)
}

fn same_variant(variant: &Variant, selected: &SelectedVariant) -> bool {
    same_meta(&variant.meta, &selected.meta)
        && variant.stored_seq == selected.stored_seq
        && variant.vary_fields == selected.vary_fields
        && variant.snapshot == selected.snapshot
}

fn find_variant_mut<'a>(
    inner: &'a mut Inner,
    url: &str,
    selected: &SelectedVariant,
) -> Option<&'a mut Variant> {
    inner
        .entries
        .get_mut(url)?
        .iter_mut()
        .find(|variant| same_variant(variant, selected))
}

fn remove_selected(inner: &mut Inner, url: &str, selected: &SelectedVariant) {
    let emptied = if let Some(variants) = inner.entries.get_mut(url) {
        if let Some(index) = variants.iter().position(|v| same_variant(v, selected)) {
            variants.remove(index);
        }
        variants.is_empty()
    } else {
        false
    };
    if emptied {
        inner.entries.remove(url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{BackendResponse, Conditionals, HttpBackend, MaybeSend};
    use bytes::Bytes;
    use http::{HeaderMap, HeaderValue};
    use std::collections::VecDeque;
    use std::future::Future;

    struct MockBackend {
        responses: Mutex<VecDeque<Result<BackendResponse, MockError>>>,
        calls: Mutex<usize>,
    }

    #[derive(Debug, thiserror::Error)]
    #[error("mock backend error")]
    struct MockError;

    impl MockBackend {
        fn new(responses: Vec<Result<BackendResponse, MockError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                calls: Mutex::new(0),
            }
        }

        fn calls(&self) -> usize {
            *self.calls.lock().unwrap()
        }

        fn remaining(&self) -> usize {
            self.responses.lock().unwrap().len()
        }

        fn pop_response(&self) -> Option<Result<BackendResponse, MockError>> {
            *self.calls.lock().unwrap() += 1;
            self.responses.lock().unwrap().pop_front()
        }
    }

    impl HttpBackend for MockBackend {
        type Error = MockError;

        fn forwards_request_headers(&self) -> bool {
            true
        }

        fn fetch(
            &self,
            _url: &str,
            _conditionals: Conditionals,
        ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
            let next = self.pop_response();
            async move {
                match next {
                    Some(Ok(r)) => Ok(r),
                    Some(Err(e)) => Err(e),
                    None => Err(MockError),
                }
            }
        }

        fn fetch_with_headers(
            &self,
            _url: &str,
            _conditionals: Conditionals,
            _request_headers: &HeaderMap,
        ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
            let next = self.pop_response();
            async move {
                match next {
                    Some(Ok(r)) => Ok(r),
                    Some(Err(e)) => Err(e),
                    None => Err(MockError),
                }
            }
        }
    }

    struct FetchOnlyBackend {
        responses: Mutex<VecDeque<Result<BackendResponse, MockError>>>,
        calls: Mutex<usize>,
    }

    impl FetchOnlyBackend {
        fn new(responses: Vec<Result<BackendResponse, MockError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                calls: Mutex::new(0),
            }
        }

        fn calls(&self) -> usize {
            *self.calls.lock().unwrap()
        }
    }

    impl HttpBackend for FetchOnlyBackend {
        type Error = MockError;

        fn fetch(
            &self,
            _url: &str,
            _conditionals: Conditionals,
        ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
            *self.calls.lock().unwrap() += 1;
            let next = self.responses.lock().unwrap().pop_front();
            async move { next.unwrap_or_else(|| Err(MockError)) }
        }
    }

    struct RecordingBackend {
        responses: Mutex<VecDeque<Result<BackendResponse, MockError>>>,
        calls: Mutex<usize>,
        conditionals_seen: Mutex<Vec<Conditionals>>,
        headers_seen: Mutex<Vec<HeaderMap>>,
    }

    impl RecordingBackend {
        fn new(responses: Vec<Result<BackendResponse, MockError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                calls: Mutex::new(0),
                conditionals_seen: Mutex::new(Vec::new()),
                headers_seen: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> usize {
            *self.calls.lock().unwrap()
        }

        fn conditionals_seen(&self) -> Vec<Conditionals> {
            self.conditionals_seen.lock().unwrap().clone()
        }

        fn headers_seen(&self) -> Vec<HeaderMap> {
            self.headers_seen.lock().unwrap().clone()
        }

        fn pop_response(
            &self,
            conditionals: Conditionals,
            headers: HeaderMap,
        ) -> Option<Result<BackendResponse, MockError>> {
            *self.calls.lock().unwrap() += 1;
            self.conditionals_seen.lock().unwrap().push(conditionals);
            self.headers_seen.lock().unwrap().push(headers);
            self.responses.lock().unwrap().pop_front()
        }
    }

    impl HttpBackend for RecordingBackend {
        type Error = MockError;

        fn forwards_request_headers(&self) -> bool {
            true
        }

        fn fetch(
            &self,
            _url: &str,
            conditionals: Conditionals,
        ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
            let next = self.pop_response(conditionals, HeaderMap::new());
            async move { next.unwrap_or_else(|| Err(MockError)) }
        }

        fn fetch_with_headers(
            &self,
            _url: &str,
            conditionals: Conditionals,
            request_headers: &HeaderMap,
        ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
            let next = self.pop_response(conditionals, request_headers.clone());
            async move { next.unwrap_or_else(|| Err(MockError)) }
        }
    }

    struct GeneratingBackend {
        calls: Mutex<Vec<String>>,
    }

    impl GeneratingBackend {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }

        fn count(&self, url: &str) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|seen| seen.as_str() == url)
                .count()
        }
    }

    impl HttpBackend for GeneratingBackend {
        type Error = MockError;

        fn fetch(
            &self,
            url: &str,
            _conditionals: Conditionals,
        ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
            self.calls.lock().unwrap().push(url.to_string());
            let resp = resp_200(url, "max-age=600");
            async move { Ok(resp) }
        }
    }

    fn resp_200(body: &str, cache_control: &str) -> BackendResponse {
        let mut headers = HeaderMap::new();
        headers.insert(http::header::CACHE_CONTROL, cache_control.parse().unwrap());
        BackendResponse {
            status: 200,
            headers,
            body: Bytes::copy_from_slice(body.as_bytes()),
        }
    }

    fn resp_200_with_etag(body: &str, cache_control: &str, etag: &str) -> BackendResponse {
        let mut headers = HeaderMap::new();
        headers.insert(http::header::CACHE_CONTROL, cache_control.parse().unwrap());
        headers.insert(http::header::ETAG, etag.parse().unwrap());
        BackendResponse {
            status: 200,
            headers,
            body: Bytes::copy_from_slice(body.as_bytes()),
        }
    }

    fn resp_200_vary(body: &str, cache_control: &str, vary: &str) -> BackendResponse {
        let mut resp = resp_200(body, cache_control);
        resp.headers
            .insert(http::header::VARY, vary.parse().unwrap());
        resp
    }

    fn resp_200_vary_etag(
        body: &str,
        cache_control: &str,
        etag: &str,
        vary: &str,
    ) -> BackendResponse {
        let mut resp = resp_200_with_etag(body, cache_control, etag);
        resp.headers
            .insert(http::header::VARY, vary.parse().unwrap());
        resp
    }

    enum Step {
        Gated(tokio::sync::oneshot::Receiver<BackendResponse>),
        Ready(BackendResponse),
    }

    struct InterleavedBackend {
        steps: Mutex<VecDeque<Step>>,
        started: tokio::sync::mpsc::UnboundedSender<String>,
    }

    impl InterleavedBackend {
        fn pop_step(&self, url: &str) -> Option<Step> {
            let step = self.steps.lock().unwrap().pop_front();
            let _ = self.started.send(url.to_string());
            step
        }
    }

    impl HttpBackend for InterleavedBackend {
        type Error = MockError;

        fn forwards_request_headers(&self) -> bool {
            true
        }

        fn fetch(
            &self,
            url: &str,
            _conditionals: Conditionals,
        ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
            let step = self.pop_step(url);
            async move {
                match step {
                    Some(Step::Ready(resp)) => Ok(resp),
                    Some(Step::Gated(rx)) => rx.await.map_err(|_| MockError),
                    None => Err(MockError),
                }
            }
        }

        fn fetch_with_headers(
            &self,
            url: &str,
            _conditionals: Conditionals,
            _request_headers: &HeaderMap,
        ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
            let step = self.pop_step(url);
            async move {
                match step {
                    Some(Step::Ready(resp)) => Ok(resp),
                    Some(Step::Gated(rx)) => rx.await.map_err(|_| MockError),
                    None => Err(MockError),
                }
            }
        }
    }

    fn resp_304(cache_control: Option<&str>, etag: Option<&str>) -> BackendResponse {
        resp_304_vary(cache_control, etag, None)
    }

    fn resp_304_vary(
        cache_control: Option<&str>,
        etag: Option<&str>,
        vary: Option<&str>,
    ) -> BackendResponse {
        let mut headers = HeaderMap::new();
        if let Some(cache_control) = cache_control {
            headers.insert(http::header::CACHE_CONTROL, cache_control.parse().unwrap());
        }
        if let Some(etag) = etag {
            headers.insert(http::header::ETAG, etag.parse().unwrap());
        }
        if let Some(vary) = vary {
            headers.insert(http::header::VARY, vary.parse().unwrap());
        }
        BackendResponse {
            status: 304,
            headers,
            body: Bytes::new(),
        }
    }

    fn make_variant(
        body: &[u8],
        etag: &str,
        fresh_for: Duration,
        stored_at: SystemTime,
        vary_fields: Vec<HeaderName>,
        snapshot: Vec<Vec<HeaderValue>>,
    ) -> Variant {
        Variant {
            meta: CacheMeta {
                etag: Some(etag.to_string()),
                last_modified: None,
                stored_at,
                fresh_for,
                stale_for: Duration::ZERO,
            },
            body: Bytes::copy_from_slice(body),
            last_used: 0,
            stored_seq: 0,
            vary_fields,
            snapshot,
        }
    }

    fn seed_variant<B: HttpBackend>(cache: &HttpCache<B>, url: &str, mut variant: Variant) {
        let mut inner = cache.inner.lock().unwrap();
        inner.seq = inner.seq.saturating_add(1);
        variant.last_used = inner.seq;
        variant.stored_seq = inner.seq;
        inner
            .entries
            .entry(url.to_string())
            .or_default()
            .push(variant);
    }

    fn seed_entry<B: HttpBackend>(
        cache: &HttpCache<B>,
        url: &str,
        body: &'static [u8],
        fresh_for: Duration,
        stored_at: SystemTime,
    ) {
        seed_variant(
            cache,
            url,
            make_variant(body, "\"v0\"", fresh_for, stored_at, Vec::new(), Vec::new()),
        );
    }

    fn stored_meta<B: HttpBackend>(cache: &HttpCache<B>, url: &str) -> Option<CacheMeta> {
        cache
            .inner
            .lock()
            .unwrap()
            .entries
            .get(url)
            .and_then(|variants| variants.first())
            .map(|variant| variant.meta.clone())
    }

    fn stored_body<B: HttpBackend>(cache: &HttpCache<B>, url: &str) -> Option<Bytes> {
        cache
            .inner
            .lock()
            .unwrap()
            .entries
            .get(url)
            .and_then(|variants| variants.first())
            .map(|variant| variant.body.clone())
    }

    fn variant_count<B: HttpBackend>(cache: &HttpCache<B>, url: &str) -> usize {
        cache
            .inner
            .lock()
            .unwrap()
            .entries
            .get(url)
            .map_or(0, Vec::len)
    }

    fn req_with_lang(value: &str) -> HeaderMap {
        req_from_pairs(&[("accept-language", value)])
    }

    fn req_from_pairs(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(
                name.parse::<HeaderName>().unwrap(),
                value.parse::<HeaderValue>().unwrap(),
            );
        }
        headers
    }

    fn snapshot_al(value: Option<&str>) -> Vec<Vec<HeaderValue>> {
        match value {
            Some(value) => vec![vec![value.parse().unwrap()]],
            None => vec![Vec::new()],
        }
    }

    fn variant_for_lang<B: HttpBackend>(cache: &HttpCache<B>, url: &str, lang: &str) -> Variant {
        let inner = cache.inner.lock().unwrap();
        inner
            .entries
            .get(url)
            .unwrap()
            .iter()
            .find(|variant| variant.snapshot == snapshot_al(Some(lang)))
            .unwrap()
            .clone()
    }

    #[tokio::test]
    async fn two_hundred_stores_body_and_meta() {
        let backend = MockBackend::new(vec![Ok(resp_200("hello", "max-age=600"))]);
        let cache = HttpCache::new(backend);

        let (body, policy, meta) = cache.fetch("https://example.test/a").await.unwrap();
        assert_eq!(body, Bytes::from_static(b"hello"));
        assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 600_000 });
        let meta = meta.expect("200 with cacheable policy yields meta");
        assert_eq!(meta.fresh_for, Duration::from_secs(600));
        assert_eq!(meta.stale_for, Duration::ZERO);
    }

    #[tokio::test]
    async fn fresh_entry_short_circuits_no_backend_call() {
        let backend = MockBackend::new(vec![
            Ok(resp_200("first", "max-age=600")),
            Ok(resp_200("should-not-happen", "max-age=1")),
        ]);
        let cache = HttpCache::new(backend);

        let (body1, policy1, _) = cache.fetch("https://example.test/b").await.unwrap();
        assert_eq!(body1, Bytes::from_static(b"first"));
        assert_eq!(policy1, CachePolicy::Ttl { ttl_ms: 600_000 });

        let (body2, policy2, _) = cache.fetch("https://example.test/b").await.unwrap();
        assert_eq!(
            body2,
            Bytes::from_static(b"first"),
            "fresh hit serves cached body"
        );
        assert_eq!(policy2, CachePolicy::Ttl { ttl_ms: 600_000 });

        assert_eq!(cache.backend.calls(), 1);
        assert_eq!(
            cache.backend.remaining(),
            1,
            "second canned response untouched"
        );
    }

    #[tokio::test]
    async fn not_modified_returns_cached_body() {
        let backend = MockBackend::new(vec![
            Ok(resp_200_with_etag(
                "payload",
                "max-age=0, stale-while-revalidate=60",
                "\"v1\"",
            )),
            Ok(resp_304(None, Some("\"v1\""))),
        ]);
        let cache = HttpCache::new(backend);

        let (body1, _, _) = cache.fetch("https://example.test/c").await.unwrap();
        assert_eq!(body1, Bytes::from_static(b"payload"));

        let (body2, _, meta2) = cache.fetch("https://example.test/c").await.unwrap();
        assert_eq!(
            body2,
            Bytes::from_static(b"payload"),
            "304 served cached body"
        );
        assert!(meta2.is_some(), "304 still yields cached meta");
    }

    #[tokio::test]
    async fn no_store_returns_no_cache_and_stores_nothing() {
        let backend = MockBackend::new(vec![Ok(resp_200("ephemeral", "no-store"))]);
        let cache = HttpCache::new(backend);

        let (body, policy, meta) = cache.fetch("https://example.test/d").await.unwrap();
        assert_eq!(body, Bytes::from_static(b"ephemeral"));
        assert_eq!(policy, CachePolicy::NoCache);
        assert!(meta.is_none(), "no-store must not produce meta");
        assert!(stored_meta(&cache, "https://example.test/d").is_none());
    }

    #[tokio::test]
    async fn malformed_cache_control_degrades_to_no_cache() {
        let backend = MockBackend::new(vec![Ok(resp_200("body", "max-age=abc"))]);
        let cache = HttpCache::new(backend);

        let (body, policy, meta) = cache.fetch("https://example.test/f").await.unwrap();
        assert_eq!(body, Bytes::from_static(b"body"));
        assert_eq!(policy, CachePolicy::NoCache);
        assert!(meta.is_none());
        assert!(stored_meta(&cache, "https://example.test/f").is_none());
    }

    #[tokio::test]
    async fn non_two_hundred_is_not_cached() {
        let backend = MockBackend::new(vec![Ok(BackendResponse {
            status: 404,
            headers: HeaderMap::new(),
            body: Bytes::copy_from_slice(b"missing"),
        })]);
        let cache = HttpCache::new(backend);

        let (body, policy, meta) = cache.fetch("https://example.test/g").await.unwrap();
        assert_eq!(body, Bytes::from_static(b"missing"));
        assert_eq!(policy, CachePolicy::NoCache);
        assert!(meta.is_none());
        assert!(stored_meta(&cache, "https://example.test/g").is_none());
    }

    #[tokio::test]
    async fn overflow_max_age_caches_saturated() {
        let backend = MockBackend::new(vec![
            Ok(resp_200("big", "max-age=99999999999999999999999")),
            Ok(resp_200("second", "max-age=1")),
        ]);
        let cache = HttpCache::new(backend);

        let (body, policy, _) = cache.fetch("https://example.test/h").await.unwrap();
        assert_eq!(body, Bytes::from_static(b"big"));
        assert_eq!(policy, CachePolicy::Ttl { ttl_ms: u64::MAX });

        let (body2, policy2, meta2) = cache.fetch("https://example.test/h").await.unwrap();
        assert_eq!(body2, Bytes::from_static(b"big"));
        assert_eq!(policy2, CachePolicy::Ttl { ttl_ms: u64::MAX });
        assert!(meta2.is_some());
        assert_eq!(cache.backend.calls(), 1);
    }

    #[tokio::test]
    async fn not_modified_without_cached_body_is_typed_error() {
        let backend = MockBackend::new(vec![Ok(resp_304(None, Some("\"v1\"")))]);
        let cache = HttpCache::new(backend);

        let err = cache.fetch("https://example.test/e").await.unwrap_err();
        assert!(
            matches!(err, HttpError::NotModifiedWithoutCachedBody { .. }),
            "got {err:?}"
        );
    }

    #[tokio::test]
    async fn not_modified_restarts_freshness_window() {
        let backend = MockBackend::new(vec![Ok(resp_304(None, Some("\"v1\"")))]);
        let cache = HttpCache::new(backend);
        let url = "https://example.test/refresh";
        seed_entry(
            &cache,
            url,
            b"cached",
            Duration::from_secs(60),
            SystemTime::now() - Duration::from_secs(3600),
        );

        let (body, policy, meta) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"cached"));
        assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 60_000 });
        assert_eq!(
            meta.expect("304 yields meta").etag.as_deref(),
            Some("\"v1\""),
            "304 fields update the stored entry"
        );

        let (body2, _, _) = cache.fetch(url).await.unwrap();
        assert_eq!(body2, Bytes::from_static(b"cached"));
        assert_eq!(
            cache.backend.calls(),
            1,
            "refreshed entry serves without the network"
        );
    }

    #[tokio::test]
    async fn not_modified_adopts_new_cache_control() {
        let backend = MockBackend::new(vec![Ok(resp_304(Some("max-age=300"), None))]);
        let cache = HttpCache::new(backend);
        let url = "https://example.test/new-window";
        seed_entry(
            &cache,
            url,
            b"cached",
            Duration::from_secs(60),
            SystemTime::now() - Duration::from_secs(3600),
        );

        let (_, policy, _) = cache.fetch(url).await.unwrap();
        assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 300_000 });
        let stored = stored_meta(&cache, url).unwrap();
        assert_eq!(stored.fresh_for, Duration::from_secs(300));
    }

    #[tokio::test]
    async fn not_modified_with_no_store_evicts_and_returns_no_cache() {
        let backend = MockBackend::new(vec![Ok(resp_304(Some("no-store"), None))]);
        let cache = HttpCache::new(backend);
        let url = "https://example.test/no-resurrect";
        seed_entry(
            &cache,
            url,
            b"cached",
            Duration::from_secs(60),
            SystemTime::now() - Duration::from_secs(3600),
        );

        let (body, policy, meta) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"cached"));
        assert_eq!(policy, CachePolicy::NoCache);
        assert!(meta.is_none());
        assert_eq!(variant_count(&cache, url), 0);
    }

    #[tokio::test]
    async fn not_modified_with_malformed_cache_control_still_serves() {
        let backend = MockBackend::new(vec![Ok(resp_304(Some("max-age=abc"), None))]);
        let cache = HttpCache::new(backend);
        let url = "https://example.test/malformed-304";
        let stored_at = SystemTime::now() - Duration::from_secs(3600);
        seed_entry(&cache, url, b"cached", Duration::from_secs(60), stored_at);

        let (body, policy, _) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"cached"));
        assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 60_000 });
        let stored = stored_meta(&cache, url).unwrap();
        assert_eq!(stored.stored_at, stored_at);
    }

    #[tokio::test]
    async fn not_modified_refresh_does_not_clobber_concurrent_store() {
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
        let backend = InterleavedBackend {
            steps: Mutex::new(
                vec![
                    Step::Gated(release_rx),
                    Step::Ready(resp_200_with_etag("new", "max-age=600", "\"v2\"")),
                ]
                .into(),
            ),
            started: started_tx,
        };
        let cache = std::sync::Arc::new(HttpCache::new(backend));
        let url = "https://example.test/lost-update";
        seed_entry(
            &cache,
            url,
            b"old",
            Duration::from_secs(60),
            SystemTime::now() - Duration::from_secs(3600),
        );

        let racing = {
            let cache = std::sync::Arc::clone(&cache);
            tokio::spawn(async move { cache.fetch(url).await })
        };
        assert_eq!(
            started_rx.recv().await.as_deref(),
            Some(url),
            "racing fetch must be parked inside the backend before the writer runs"
        );

        let (_, _, writer_meta) = cache.fetch(url).await.unwrap();
        assert_eq!(
            writer_meta.unwrap().etag.as_deref(),
            Some("\"v2\""),
            "writer fetch stores the newer validator first"
        );

        release_tx.send(resp_304(None, None)).unwrap();
        racing.await.unwrap().unwrap();

        let stored = stored_meta(&cache, url).unwrap();
        assert_eq!(
            stored.etag.as_deref(),
            Some("\"v2\""),
            "a late 304 must not roll the entry back to the pre-await clone"
        );
        assert_eq!(stored.fresh_for, Duration::from_secs(600));
    }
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
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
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
    async fn concurrent_200_stores_keep_meta_and_body_paired() {
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
        let backend = InterleavedBackend {
            steps: Mutex::new(
                vec![
                    Step::Gated(release_rx),
                    Step::Ready(resp_200_with_etag("body-b", "max-age=600", "\"b\"")),
                ]
                .into(),
            ),
            started: started_tx,
        };
        let cache = std::sync::Arc::new(HttpCache::new(backend));
        let url = "https://example.test/concurrent-200";
        let racing = {
            let cache = std::sync::Arc::clone(&cache);
            tokio::spawn(async move { cache.fetch(url).await })
        };
        assert_eq!(started_rx.recv().await.as_deref(), Some(url));
        let (writer_body, _, writer_meta) = cache.fetch(url).await.unwrap();
        assert_eq!(writer_body, Bytes::from_static(b"body-b"));
        assert_eq!(writer_meta.unwrap().etag.as_deref(), Some("\"b\""));
        release_tx
            .send(resp_200_with_etag("body-a", "max-age=600", "\"a\""))
            .unwrap();
        let (racing_body, _, racing_meta) = racing.await.unwrap().unwrap();
        assert_eq!(racing_body, Bytes::from_static(b"body-a"));
        assert_eq!(racing_meta.unwrap().etag.as_deref(), Some("\"a\""));
        let stored = stored_meta(&cache, url).unwrap();
        let body = stored_body(&cache, url).unwrap();
        let paired = matches!(
            (body.as_ref(), stored.etag.as_deref()),
            (b"body-a", Some("\"a\"")) | (b"body-b", Some("\"b\""))
        );
        assert!(paired, "meta and body must describe one response");
        assert_eq!(body, Bytes::from_static(b"body-a"));
        assert_eq!(stored.etag.as_deref(), Some("\"a\""));
        let (fresh_body, _, fresh_meta) = cache.fetch(url).await.unwrap();
        assert_eq!(fresh_body, Bytes::from_static(b"body-a"));
        assert_eq!(fresh_meta.unwrap().etag.as_deref(), Some("\"a\""));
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
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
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
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("de")),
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
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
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
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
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
                vec![HeaderName::from_static("x-mode")],
                vec![vec![HeaderValue::from_static("a")]],
            ),
        );
        let headers = req_from_pairs(&[("accept-language", "en"), ("x-mode", "a")]);
        let (body, _, _) = cache.fetch_with_headers(url, &headers).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"newer-stale"));
        assert_eq!(cache.backend.calls(), 1);
        assert_eq!(variant_count(&cache, url), 2);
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
                vec![
                    HeaderName::from_static("accept-language"),
                    HeaderName::from_static("x-mode"),
                ],
                vec![
                    vec![HeaderValue::from_static("en")],
                    vec![HeaderValue::from_static("a")],
                ],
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
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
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
                Vec::new(),
                Vec::new(),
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
                Vec::new(),
                Vec::new(),
            ),
        );
        let (body, _, _) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"newer-seq"));
        assert_eq!(cache.backend.calls(), 1);
    }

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
                    vec![HeaderName::from_static("accept-language")],
                    snapshot_al(Some(lang)),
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
                    vec![HeaderName::from_static("accept-language")],
                    snapshot_al(Some(lang)),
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
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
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
                vec![HeaderName::from_static("accept-language")],
                snapshot_al(Some("en")),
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
    async fn not_modified_with_lifetime_neutral_cache_control_refreshes() {
        for directive in ["private", "public", "must-revalidate"] {
            let backend = MockBackend::new(vec![Ok(resp_304(Some(directive), Some("\"v1\"")))]);
            let cache = HttpCache::new(backend);
            let url = "https://example.test/lifetime-neutral-304";
            let stored_at = SystemTime::now() - Duration::from_secs(3600);
            seed_entry(&cache, url, b"cached", Duration::from_secs(60), stored_at);
            let (body, policy, meta) = cache.fetch(url).await.unwrap();
            assert_eq!(body, Bytes::from_static(b"cached"), "{directive}");
            assert_eq!(policy, CachePolicy::Ttl { ttl_ms: 60_000 }, "{directive}");
            let meta = meta.unwrap();
            assert_eq!(meta.fresh_for, Duration::from_secs(60), "{directive}");
            assert_eq!(meta.etag.as_deref(), Some("\"v1\""), "{directive}");
            assert!(
                meta.stored_at > stored_at + Duration::from_secs(3500),
                "{directive}"
            );
            let (body, _, _) = cache.fetch(url).await.unwrap();
            assert_eq!(body, Bytes::from_static(b"cached"), "{directive}");
            assert_eq!(cache.backend.calls(), 1, "{directive}");
        }
    }

    #[tokio::test]
    async fn not_modified_with_no_cache_removes_variant_and_returns_no_cache() {
        let backend = MockBackend::new(vec![Ok(resp_304(Some("no-cache"), None))]);
        let cache = HttpCache::new(backend);
        let url = "https://example.test/no-cache-304";
        seed_entry(
            &cache,
            url,
            b"cached",
            Duration::from_secs(60),
            SystemTime::now() - Duration::from_secs(3600),
        );
        let (body, policy, meta) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"cached"));
        assert_eq!(policy, CachePolicy::NoCache);
        assert!(meta.is_none());
        assert_eq!(variant_count(&cache, url), 0);
    }

    #[tokio::test]
    async fn not_modified_without_validator_is_error_and_evicts() {
        let backend = RecordingBackend::new(vec![
            Ok(resp_200("payload", "max-age=0")),
            Ok(resp_304(Some("max-age=600"), None)),
            Ok(resp_200_with_etag("next", "max-age=600", "\"v9\"")),
        ]);
        let cache = HttpCache::new(backend);
        let url = "https://example.test/validatorless-304";
        let (body, _, _) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"payload"));
        let err = cache.fetch(url).await.unwrap_err();
        assert!(
            matches!(err, HttpError::NotModifiedWithoutValidator),
            "got {err:?}"
        );
        assert_eq!(variant_count(&cache, url), 0);
        let (body, _, meta) = cache.fetch(url).await.unwrap();
        assert_eq!(body, Bytes::from_static(b"next"));
        assert!(meta.is_some());
        assert_eq!(cache.backend.calls(), 3);
        assert_eq!(
            cache.backend.conditionals_seen()[1],
            Conditionals::default()
        );
        assert_eq!(
            cache.backend.conditionals_seen()[2],
            Conditionals::default()
        );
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
                expiry >= start + Duration::from_secs(10)
                    && expiry <= start + Duration::from_secs(300),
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
                expiry >= start + Duration::from_secs(10)
                    && expiry <= start + Duration::from_secs(300),
                "expiry {expiry:?} should be about 100s after {start:?}"
            );
        }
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

    #[tokio::test]
    async fn not_modified_with_lifetime_neutral_cache_control_keeps_stale_for() {
        for directive in ["private", "public", "must-revalidate"] {
            let backend = MockBackend::new(vec![Ok(resp_304(Some(directive), Some("\"v1\"")))]);
            let cache = HttpCache::new(backend);
            let url = "https://example.test/lifetime-neutral-swr-304";
            let stored_at = SystemTime::now() - Duration::from_secs(3600);
            let mut variant = make_variant(
                b"cached",
                "\"v0\"",
                Duration::from_secs(60),
                stored_at,
                Vec::new(),
                Vec::new(),
            );
            variant.meta.stale_for = Duration::from_secs(120);
            seed_variant(&cache, url, variant);
            let (body, policy, meta) = cache.fetch(url).await.unwrap();
            assert_eq!(body, Bytes::from_static(b"cached"), "{directive}");
            assert_eq!(
                policy,
                CachePolicy::StaleWhileRevalidate {
                    ttl_ms: 60_000,
                    stale_ms: 120_000
                },
                "{directive}"
            );
            let meta = meta.unwrap();
            assert_eq!(meta.fresh_for, Duration::from_secs(60), "{directive}");
            assert_eq!(meta.stale_for, Duration::from_secs(120), "{directive}");
            assert_eq!(meta.etag.as_deref(), Some("\"v1\""), "{directive}");
            assert!(
                meta.stored_at > stored_at + Duration::from_secs(3500),
                "{directive}"
            );
            let (body, _, _) = cache.fetch(url).await.unwrap();
            assert_eq!(body, Bytes::from_static(b"cached"), "{directive}");
            assert_eq!(cache.backend.calls(), 1, "{directive}");
        }
    }
}
