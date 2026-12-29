//! The URL-keyed HTTP cache, [`HttpCache`]: fresh entries skip the network,
//! stale entries revalidate with `If-None-Match` / `If-Modified-Since`, and a
//! `304` re-serves the cached body.

pub(crate) mod freshness;
mod insert;
mod revalidate;
pub(crate) mod store;
mod vary;

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use bytes::Bytes;
use gpui_query::core::CachePolicy;
use http::HeaderMap;
use thiserror::Error;

use crate::backend::{Conditionals, HttpBackend};
use crate::{CacheMeta, ParseError};
use freshness::is_fresh;
use store::{Inner, SelectedVariant, best_variant_index, remove_selected};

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

type Served = (Bytes, CachePolicy, Option<CacheMeta>);

struct CacheRequest<'a> {
    url: &'a str,
    headers: &'a HeaderMap,
}

#[derive(Clone, Copy)]
struct Timing {
    request_time: SystemTime,
    response_time: SystemTime,
}

enum Lookup {
    Fresh(Served),
    Revalidate(Option<SelectedVariant>),
}

/// A URL-keyed cache over a [`HttpBackend`]: exact-string keys (no
/// normalization), `Vary` variants with LRU eviction and a per-body size
/// cap, mutexes never held across `.await`.
pub struct HttpCache<B: HttpBackend> {
    pub(crate) backend: B,
    pub(crate) inner: Mutex<Inner>,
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
            inner.evict_while(|total| total > cap);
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
        let selected = match self.lookup(url, request_headers)? {
            Lookup::Fresh(served) => return Ok(served),
            Lookup::Revalidate(selected) => selected,
        };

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
        let timing = Timing {
            request_time,
            response_time: SystemTime::now(),
        };
        let request = CacheRequest {
            url,
            headers: request_headers,
        };

        if resp.status == 304 {
            let Some(selected) = selected else {
                return Err(HttpError::NotModifiedWithoutCachedBody {
                    url: url.to_string(),
                });
            };
            if sent_no_validator {
                let mut inner = self.lock()?;
                remove_selected(&mut inner, url, &selected);
                return Err(HttpError::NotModifiedWithoutValidator);
            }
            return self.apply_not_modified(&request, &resp.headers, &selected, timing);
        }

        if resp.status == 200 {
            return self.store_fresh(&request, resp, selected.as_ref(), timing);
        }

        Ok((resp.body, CachePolicy::NoCache, None))
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>, HttpError> {
        self.inner.lock().map_err(|_| HttpError::Poisoned)
    }

    fn lookup(&self, url: &str, request_headers: &HeaderMap) -> Result<Lookup, HttpError> {
        let mut inner = self.lock()?;
        let seq = inner.next_seq();
        let Some(variants) = inner.entries.get_mut(url) else {
            return Ok(Lookup::Revalidate(None));
        };
        let Some(index) = best_variant_index(variants, request_headers) else {
            return Ok(Lookup::Revalidate(None));
        };
        if is_fresh(&variants[index].meta) {
            variants[index].last_used = seq;
            return Ok(Lookup::Fresh(variants[index].served()));
        }
        Ok(Lookup::Revalidate(Some(SelectedVariant::from(
            &variants[index],
        ))))
    }
}
