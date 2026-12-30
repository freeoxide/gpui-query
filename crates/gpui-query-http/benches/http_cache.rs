use std::convert::Infallible;
use std::future::{Future, ready};
use std::hint::black_box;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use bytes::Bytes;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use gpui_query_http::{BackendResponse, Conditionals, HttpBackend, HttpCache, MaybeSend};
use http::{HeaderMap, HeaderValue, header};

const DEFAULT_CAP: usize = 1000;
const LARGE_CAP: usize = 1_000_000;
const VARIANT_COUNT: usize = 8;
const INSERTS_PER_REBUILD: u64 = 100;

struct StaticBackend {
    headers: HeaderMap,
    calls: Arc<AtomicUsize>,
}

impl StaticBackend {
    fn new(vary: Option<&'static str>) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=86400"),
        );
        if let Some(vary) = vary {
            headers.insert(header::VARY, HeaderValue::from_static(vary));
        }
        Self {
            headers,
            calls: Arc::default(),
        }
    }
}

impl HttpBackend for StaticBackend {
    type Error = Infallible;

    fn forwards_request_headers(&self) -> bool {
        true
    }

    fn fetch(
        &self,
        _url: &str,
        _conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, Infallible>> + MaybeSend {
        self.calls.fetch_add(1, Ordering::Relaxed);
        ready(Ok(BackendResponse {
            status: 200,
            headers: self.headers.clone(),
            body: Bytes::from_static(b"body"),
        }))
    }
}

fn poll_ready<F: Future>(future: F) -> F::Output {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the in-memory backend never suspends"),
    }
}

fn get(cache: &HttpCache<StaticBackend>, url: &str, headers: &HeaderMap) {
    let served = poll_ready(cache.fetch_with_headers(url, headers)).expect("in-memory fetch");
    black_box(served);
}

fn url_for(index: u64) -> String {
    format!("https://example.test/items/{index}")
}

fn filled_cache(cap: usize) -> HttpCache<StaticBackend> {
    let cache = HttpCache::new(StaticBackend::new(None)).with_max_entries(Some(cap));
    let headers = HeaderMap::new();
    for index in 0..DEFAULT_CAP as u64 {
        get(&cache, &url_for(index), &headers);
    }
    cache
}

fn negotiation_headers(language: usize) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, br"),
    );
    headers.insert(
        header::ACCEPT_LANGUAGE,
        HeaderValue::from_str(&format!("lang-{language}")).expect("ascii header value"),
    );
    headers
}

fn bench_fresh_hit(c: &mut Criterion, name: &str, vary: Option<&'static str>, variants: usize) {
    let backend = StaticBackend::new(vary);
    let calls = Arc::clone(&backend.calls);
    let cache = HttpCache::new(backend);
    let url = url_for(0);
    let requests: Vec<HeaderMap> = (0..variants).map(negotiation_headers).collect();
    for headers in &requests {
        get(&cache, &url, headers);
    }
    let wanted = &requests[variants - 1];
    c.bench_function(name, |b| {
        b.iter(|| get(&cache, black_box(&url), black_box(wanted)))
    });
    assert_eq!(calls.load(Ordering::Relaxed), variants);
}

fn bench_fresh_hit_no_vary(c: &mut Criterion) {
    bench_fresh_hit(c, "http_cache_fresh_hit_no_vary", None, 1);
}

fn bench_fresh_hit_vary(c: &mut Criterion) {
    bench_fresh_hit(
        c,
        "http_cache_fresh_hit_vary_3_fields_8_variants",
        Some("Accept, Accept-Encoding, Accept-Language"),
        VARIANT_COUNT,
    );
}

fn bench_insert_at_default_cap(c: &mut Criterion) {
    let cache = filled_cache(DEFAULT_CAP);
    let headers = HeaderMap::new();
    let mut next = DEFAULT_CAP as u64;
    c.bench_function("http_cache_insert_at_default_cap_1000", |b| {
        b.iter_batched(
            || {
                next += 1;
                url_for(next)
            },
            |url| get(&cache, &url, &headers),
            BatchSize::SmallInput,
        )
    });
}

fn time_inserts_under_large_cap(count: u64) -> Duration {
    let cache = filled_cache(LARGE_CAP);
    let headers = HeaderMap::new();
    let first = DEFAULT_CAP as u64;
    let urls: Vec<String> = (first..first + count).map(url_for).collect();
    let start = Instant::now();
    for url in &urls {
        get(&cache, url, &headers);
    }
    start.elapsed()
}

fn bench_insert_under_large_cap(c: &mut Criterion) {
    c.bench_function("http_cache_insert_into_1000_entries_under_cap", |b| {
        b.iter_custom(|iterations| {
            let mut elapsed = Duration::ZERO;
            let mut remaining = iterations;
            while remaining > 0 {
                let count = remaining.min(INSERTS_PER_REBUILD);
                elapsed += time_inserts_under_large_cap(count);
                remaining -= count;
            }
            elapsed
        })
    });
}

criterion_group!(
    benches,
    bench_fresh_hit_no_vary,
    bench_fresh_hit_vary,
    bench_insert_at_default_cap,
    bench_insert_under_large_cap
);
criterion_main!(benches);
