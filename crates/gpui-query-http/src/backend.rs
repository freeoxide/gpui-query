//! A library-agnostic conditional `GET` so [`HttpCache`](crate::HttpCache)
//! stays client-agnostic; the crate ships
//! [`ReqwestBackend`](crate::reqwest_backend::ReqwestBackend) behind `reqwest`.

use std::future::Future;

use bytes::Bytes;
use http::HeaderMap;

use crate::CacheMeta;

/// Validators for a revalidation fetch: attach whichever are `Some`, and a
/// server that still matches answers `304`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conditionals {
    /// `If-None-Match` value, from a cached `ETag`.
    pub if_none_match: Option<String>,
    /// `If-Modified-Since` value, from a cached `Last-Modified`.
    pub if_modified_since: Option<String>,
}

impl Conditionals {
    /// Validators from cached `meta`; `None` yields the empty default.
    pub fn from_meta(meta: Option<&CacheMeta>) -> Self {
        let Some(meta) = meta else {
            return Self::default();
        };
        Self {
            if_none_match: meta.etag.clone(),
            if_modified_since: meta.last_modified.clone(),
        }
    }
}

/// An owned, client-agnostic response that outlives the underlying connection.
#[derive(Clone, Debug)]
pub struct BackendResponse {
    /// Raw status code; `HttpCache` stores only `200` and answers `304` from its entry.
    pub status: u16,
    /// Response headers; `Cache-Control`, `ETag`, `Last-Modified`, and `Vary` decide storage.
    pub headers: HeaderMap,
    /// Complete body, returned to the caller even when the response is not stored.
    pub body: Bytes,
}

/// [`Send`] alias for [`HttpBackend::fetch`]'s future on native targets.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: ?Sized + Send> MaybeSend for T {}

/// No-op on `wasm32`: single-threaded, and JS interop futures are `!Send`.
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSend for T {}

/// A conditional `GET` backend: attach the [`Conditionals`] validators when
/// present and translate the native response into [`BackendResponse`]. The
/// [`MaybeSend`] future makes the trait non-object-safe, so dispatch is
/// static via [`HttpCache<B>`](crate::HttpCache).
pub trait HttpBackend: Send + Sync {
    /// The underlying client's native error type.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Performs a conditional `GET` against `url`.
    fn fetch(
        &self,
        url: &str,
        conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, Self::Error>> + MaybeSend;

    /// Returns `true` when `fetch_with_headers` forwards caller headers to the origin.
    fn forwards_request_headers(&self) -> bool {
        false
    }

    /// Performs a conditional `GET`, forwarding `request_headers`.
    ///
    /// The default delegates to [`fetch`](Self::fetch) and drops
    /// `request_headers`; backends that can send arbitrary request headers
    /// must override this method, forward them, and return `true` from
    /// [`forwards_request_headers`](Self::forwards_request_headers). Otherwise
    /// the cache declines to store a `Vary` response for a request with
    /// headers, so a dropped header cannot poison a variant.
    fn fetch_with_headers(
        &self,
        url: &str,
        conditionals: Conditionals,
        request_headers: &HeaderMap,
    ) -> impl Future<Output = Result<BackendResponse, Self::Error>> + MaybeSend {
        async move {
            let _ = request_headers;
            self.fetch(url, conditionals).await
        }
    }
}
