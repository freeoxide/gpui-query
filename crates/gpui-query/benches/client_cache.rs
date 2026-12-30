use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use gpui::TestAppContext;
use gpui_query::client::{QueryClient, current_time_ms};
use gpui_query::core::{CachePolicy, QueryError, QueryKey, QueryKeyFilter, RequestPolicy};

const ENTRIES: usize = 10_000;
const GROUPS: usize = 100;
const LONG_MS: u64 = 24 * 60 * 60 * 1000;
const VALUE: &str = "value";

fn key(index: usize) -> QueryKey {
    let group = format!("group-{}", index % GROUPS);
    let id = index.to_string();
    QueryKey::from([group.as_str(), id.as_str()])
}

fn filled_client(cx: &TestAppContext) -> QueryClient {
    let mut client = QueryClient::with_policies(
        CachePolicy::Ttl { ttl_ms: LONG_MS },
        RequestPolicy::default(),
    )
    .with_gc_time(LONG_MS);
    cx.update(|cx| {
        for index in 0..ENTRIES {
            client
                .prepare_fetch_query::<String, QueryError>(key(index), cx)
                .expect("a new key accepts a fetch")
                .complete_success(VALUE.to_string(), cx);
        }
    });
    assert_eq!(client.all_queries::<String, QueryError>().len(), ENTRIES);
    client
}

fn bench_insert_at_cap(c: &mut Criterion) {
    let cx = TestAppContext::single();
    let mut client = filled_client(&cx);
    let mut next = ENTRIES;
    c.bench_function("insert_at_cap", |b| {
        b.iter_batched(
            || {
                next += 1;
                key(next)
            },
            |new_key| {
                cx.update(|cx| {
                    black_box(client.resource::<String, QueryError>(new_key, cx));
                })
            },
            BatchSize::SmallInput,
        )
    });
}

fn bench_gc_sweep(c: &mut Criterion) {
    let cx = TestAppContext::single();
    let mut client = filled_client(&cx);
    let now_ms = current_time_ms();
    c.bench_function("gc_sweep_10k", |b| {
        b.iter(|| cx.read(|cx| client.gc_with_time(black_box(now_ms), cx)))
    });
    assert_eq!(client.all_queries::<String, QueryError>().len(), ENTRIES);
}

fn bench_invalidate_prefix(c: &mut Criterion) {
    let cx = TestAppContext::single();
    let mut client = filled_client(&cx);
    let prefix = QueryKey::from(["group-0"]);
    c.bench_function("invalidate_prefix_10k", |b| {
        b.iter(|| {
            cx.update(|cx| {
                client.invalidate_queries(&QueryKeyFilter::Prefix(black_box(&prefix)), cx)
            })
        })
    });
}

fn bench_invalidate_exact(c: &mut Criterion) {
    let cx = TestAppContext::single();
    let mut client = filled_client(&cx);
    let target = key(ENTRIES / 2);
    c.bench_function("invalidate_exact_10k", |b| {
        b.iter(|| {
            cx.update(|cx| {
                client.invalidate_queries(&QueryKeyFilter::Exact(black_box(&target)), cx)
            })
        })
    });
}

fn bench_lookup_hit(c: &mut Criterion) {
    let cx = TestAppContext::single();
    let client = filled_client(&cx);
    let target = key(ENTRIES / 2);
    assert!(client.query::<String, QueryError>(&target).is_some());
    c.bench_function("lookup_hit", |b| {
        b.iter(|| client.query::<String, QueryError>(black_box(&target)))
    });
}

criterion_group!(
    benches,
    bench_insert_at_cap,
    bench_gc_sweep,
    bench_invalidate_prefix,
    bench_invalidate_exact,
    bench_lookup_hit
);
criterion_main!(benches);
