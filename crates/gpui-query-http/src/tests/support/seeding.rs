use std::time::{Duration, SystemTime};

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue};

use crate::CacheMeta;
use crate::backend::HttpBackend;
use crate::cache::HttpCache;
use crate::cache::store::Variant;

pub(crate) type Selecting = (Vec<HeaderName>, Vec<Vec<HeaderValue>>);

pub(crate) fn make_variant(
    body: &[u8],
    etag: &str,
    fresh_for: Duration,
    stored_at: SystemTime,
    (vary_fields, snapshot): Selecting,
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

pub(crate) fn seed_variant<B: HttpBackend>(cache: &HttpCache<B>, url: &str, mut variant: Variant) {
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

pub(crate) fn seed_entry<B: HttpBackend>(
    cache: &HttpCache<B>,
    url: &str,
    body: &'static [u8],
    fresh_for: Duration,
    stored_at: SystemTime,
) {
    seed_variant(
        cache,
        url,
        make_variant(
            body,
            "\"v0\"",
            fresh_for,
            stored_at,
            (Vec::new(), Vec::new()),
        ),
    );
}

pub(crate) fn stored_meta<B: HttpBackend>(cache: &HttpCache<B>, url: &str) -> Option<CacheMeta> {
    cache
        .inner
        .lock()
        .unwrap()
        .entries
        .get(url)
        .and_then(|variants| variants.first())
        .map(|variant| variant.meta.clone())
}

pub(crate) fn stored_body<B: HttpBackend>(cache: &HttpCache<B>, url: &str) -> Option<Bytes> {
    cache
        .inner
        .lock()
        .unwrap()
        .entries
        .get(url)
        .and_then(|variants| variants.first())
        .map(|variant| variant.body.clone())
}

pub(crate) fn variant_count<B: HttpBackend>(cache: &HttpCache<B>, url: &str) -> usize {
    cache
        .inner
        .lock()
        .unwrap()
        .entries
        .get(url)
        .map_or(0, Vec::len)
}

pub(crate) fn req_with_lang(value: &str) -> HeaderMap {
    req_from_pairs(&[("accept-language", value)])
}

pub(crate) fn req_with_langs(values: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(
            http::header::ACCEPT_LANGUAGE,
            value.parse::<HeaderValue>().unwrap(),
        );
    }
    headers
}

pub(crate) fn req_from_pairs(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.insert(
            name.parse::<HeaderName>().unwrap(),
            value.parse::<HeaderValue>().unwrap(),
        );
    }
    headers
}

pub(crate) fn snapshot_al(value: Option<&str>) -> Vec<Vec<HeaderValue>> {
    match value {
        Some(value) => vec![vec![value.parse().unwrap()]],
        None => vec![Vec::new()],
    }
}

pub(crate) fn variant_for_lang<B: HttpBackend>(
    cache: &HttpCache<B>,
    url: &str,
    lang: &str,
) -> Variant {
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
