use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use gpui::{BorrowAppContext as _, TestAppContext};
use gpui_query::client::{
    NoopPersister, PersistFilter, PersistHandle, PersistOptions, PersistSnapshot, PersistedEntry,
    QueryClient, current_time_ms, hydrate_with_snapshot,
};
use gpui_query::core::{CachePolicy, QueryError, QueryKey, RequestPolicy};
use serde_json::Value;

const SMALL_ENTRIES: usize = 1_000;
const LARGE_ENTRIES: usize = 10_000;
const LONG_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_AGE: Duration = Duration::from_millis(LONG_MS);
const VALUE: &str = "value";

fn key(index: usize) -> QueryKey {
    let id = index.to_string();
    QueryKey::from(["items", id.as_str()])
}

fn new_client() -> QueryClient {
    QueryClient::with_policies(
        CachePolicy::Ttl { ttl_ms: LONG_MS },
        RequestPolicy::default(),
    )
    .with_gc_time(LONG_MS)
}

fn serialize(value: &String) -> Value {
    serde_json::to_value(value).unwrap_or_default()
}

fn deserialize(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn set_value(cx: &TestAppContext, target: &QueryKey) {
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>(target.clone(), VALUE.to_string(), cx);
        })
    });
    cx.run_until_parked();
}

fn persisting_client(cx: &TestAppContext, entries: usize) -> PersistHandle {
    cx.update(|cx| {
        cx.set_global(new_client());
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_serializer::<String, QueryError>(serialize);
            for index in 0..entries {
                client
                    .prepare_fetch_query::<String, QueryError>(key(index), cx)
                    .expect("a new key accepts a fetch")
                    .complete_success(VALUE.to_string(), cx);
            }
            let snapshot = client.collect_persist_snapshot(&PersistFilter::All, MAX_AGE, cx);
            assert_eq!(snapshot.entries.len(), entries);
            let options = PersistOptions {
                debounce: Duration::ZERO,
                ..PersistOptions::default()
            };
            client.persist_with(NoopPersister, options, cx)
        })
    })
}

fn bench_flush_one_dirty(c: &mut Criterion, name: &str, entries: usize) {
    let cx = TestAppContext::single();
    let _handle = persisting_client(&cx, entries);
    let target = key(0);
    set_value(&cx, &target);
    c.bench_function(name, |b| b.iter(|| set_value(&cx, black_box(&target))));
}

fn bench_flush_one_dirty_of_1000(c: &mut Criterion) {
    bench_flush_one_dirty(c, "flush_one_dirty_of_1000", SMALL_ENTRIES);
}

fn bench_flush_one_dirty_of_10000(c: &mut Criterion) {
    bench_flush_one_dirty(c, "flush_one_dirty_of_10000", LARGE_ENTRIES);
}

fn snapshot_of(entries: usize) -> PersistSnapshot {
    let cached_at = current_time_ms();
    let mut snapshot = PersistSnapshot::new();
    snapshot.entries = (0..entries)
        .map(|index| {
            let entry = PersistedEntry {
                value: Value::from(VALUE),
                cached_at,
                cache_policy: CachePolicy::Ttl { ttl_ms: LONG_MS },
                meta: None,
            };
            (key(index).to_path(), entry)
        })
        .collect();
    snapshot
}

fn hydrate_into(cx: &TestAppContext, client: &mut QueryClient, snapshot: &PersistSnapshot) {
    cx.update(|cx| {
        hydrate_with_snapshot(client, snapshot, &PersistFilter::All, MAX_AGE, cx)
            .expect("snapshot version matches");
    });
}

fn empty_client(cx: &TestAppContext) -> QueryClient {
    cx.update(|_| {});
    cx.run_until_parked();
    let mut client = new_client();
    client.register_deserializer::<String, QueryError>(deserialize);
    client
}

fn bench_hydrate(c: &mut Criterion) {
    let cx = TestAppContext::single();
    let snapshot = snapshot_of(SMALL_ENTRIES);
    let mut probe = empty_client(&cx);
    hydrate_into(&cx, &mut probe, &snapshot);
    assert_eq!(
        probe.all_queries::<String, QueryError>().len(),
        SMALL_ENTRIES
    );
    drop(probe);
    c.bench_function("hydrate_1000", |b| {
        b.iter_batched(
            || empty_client(&cx),
            |mut client| {
                hydrate_into(&cx, &mut client, black_box(&snapshot));
                client
            },
            BatchSize::PerIteration,
        )
    });
}

criterion_group!(
    benches,
    bench_flush_one_dirty_of_1000,
    bench_flush_one_dirty_of_10000,
    bench_hydrate
);
criterion_main!(benches);
