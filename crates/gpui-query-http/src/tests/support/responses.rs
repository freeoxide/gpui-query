use bytes::Bytes;
use http::HeaderMap;

use crate::backend::BackendResponse;

pub(crate) fn resp_200(body: &str, cache_control: &str) -> BackendResponse {
    let mut headers = HeaderMap::new();
    headers.insert(http::header::CACHE_CONTROL, cache_control.parse().unwrap());
    BackendResponse {
        status: 200,
        headers,
        body: Bytes::copy_from_slice(body.as_bytes()),
    }
}

pub(crate) fn resp_200_with_etag(body: &str, cache_control: &str, etag: &str) -> BackendResponse {
    let mut headers = HeaderMap::new();
    headers.insert(http::header::CACHE_CONTROL, cache_control.parse().unwrap());
    headers.insert(http::header::ETAG, etag.parse().unwrap());
    BackendResponse {
        status: 200,
        headers,
        body: Bytes::copy_from_slice(body.as_bytes()),
    }
}

pub(crate) fn resp_200_vary(body: &str, cache_control: &str, vary: &str) -> BackendResponse {
    let mut resp = resp_200(body, cache_control);
    resp.headers
        .insert(http::header::VARY, vary.parse().unwrap());
    resp
}

pub(crate) fn resp_200_vary_etag(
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

pub(crate) fn resp_304(cache_control: Option<&str>, etag: Option<&str>) -> BackendResponse {
    resp_304_vary(cache_control, etag, None)
}

pub(crate) fn resp_304_vary(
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
