use std::any::TypeId;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui::{AppContext as _, BorrowAppContext as _, Entity, Subscription, TestAppContext};

use crate::client::{QueryBucket, QueryClient};
use crate::core::*;
use crate::hook::*;
use crate::tests::test_support::*;

struct View {
    entity: Entity<QueryResource<String, QueryError>>,
    _subscription: Subscription,
}

struct ListView {
    entity: Entity<InfiniteQueryResource<String, QueryError>>,
    _subscription: Subscription,
}

#[derive(Clone, Default)]
struct Fetches(Arc<AtomicUsize>);

impl Fetches {
    fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }

    fn record(&self) -> usize {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }
}

const TTL: CachePolicy = CachePolicy::Ttl { ttl_ms: 60_000 };

fn mount(
    cx: &mut TestAppContext,
    key: &'static str,
    policy: CachePolicy,
    fetches: &Fetches,
) -> Entity<View> {
    let fetches = fetches.clone();
    let view = cx.new(|cx| {
        let (entity, _subscription) = use_query(
            QueryOptions::new(key).cache_policy(policy),
            move |_signal| {
                let fetches = fetches.clone();
                async move { Ok(format!("fetch {}", fetches.record())) }
            },
            cx,
        );
        View {
            entity,
            _subscription,
        }
    });
    cx.run_until_parked();
    view
}

fn mount_with_server_policy(
    cx: &mut TestAppContext,
    key: &'static str,
    server_policy: CachePolicy,
    fetches: &Fetches,
) -> Entity<View> {
    let fetches = fetches.clone();
    let view = cx.new(|cx| {
        let (entity, _subscription) = use_query_with_policy(
            QueryOptions::new(key).cache_policy(TTL),
            move |_signal| {
                let fetches = fetches.clone();
                async move {
                    Ok(Fetched::with_policy(
                        format!("fetch {}", fetches.record()),
                        server_policy,
                    ))
                }
            },
            cx,
        );
        View {
            entity,
            _subscription,
        }
    });
    cx.run_until_parked();
    view
}

fn mount_list(cx: &mut TestAppContext, key: &'static str, fetches: &Fetches) -> Entity<ListView> {
    let fetches = fetches.clone();
    let view = cx.new(|cx| {
        let (entity, _subscription) = use_infinite_query(
            InfiniteQueryOptions::new(key).cache_policy(TTL),
            move |_last_page: Option<&String>| {
                let fetches = fetches.clone();
                async move { Ok((format!("page {}", fetches.record()), true)) }
            },
            cx,
        );
        ListView {
            entity,
            _subscription,
        }
    });
    cx.run_until_parked();
    view
}

fn unmount<V: 'static>(cx: &mut TestAppContext, view: Entity<V>) {
    drop(view);
    cx.update(|_| {});
    cx.run_until_parked();
}

fn with_client<R>(
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut QueryClient, &mut gpui::App) -> R,
) -> R {
    cx.update(|cx| cx.update_global::<QueryClient, _>(f))
}

fn cached(cx: &mut TestAppContext, key: &'static str) -> Option<String> {
    with_client(cx, |client, cx| {
        client.get_query_data::<String, QueryError>(&QueryKey::from(key), cx)
    })
}

fn age_every_entry(cx: &mut TestAppContext) {
    with_client(cx, |client, cx| {
        let bucket = client
            .buckets
            .get_mut(&TypeId::of::<(String, QueryError)>())
            .and_then(|b| {
                b.as_any_mut()
                    .downcast_mut::<QueryBucket<String, QueryError>>()
            })
            .expect("bucket exists");
        for entry in bucket.inner.entries.values_mut() {
            entry.updated_at = 1;
        }
        for entity in bucket.all_entities() {
            entity.update(cx, |resource, _| resource.invalidate());
        }
    });
}

#[gpui::test]
fn reopening_a_view_within_the_ttl_reuses_the_cached_data(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let fetches = Fetches::default();
    let first = mount(cx, "reopen", TTL, &fetches);
    unmount(cx, first);

    let second = mount(cx, "reopen", TTL, &fetches);

    assert_eq!(fetches.count(), 1);
    let data = second.read_with(cx, |view, cx| view.entity.read(cx).data().cloned());
    assert_eq!(data.as_deref(), Some("fetch 1"));
}

#[gpui::test]
fn a_mount_after_a_prefetch_does_not_fetch_again(cx: &mut TestAppContext) {
    setup_query_client(cx);
    with_client(cx, |client, cx| {
        client
            .prepare_prefetch_query::<String, QueryError>(
                "prefetched",
                TTL,
                RequestPolicy::LatestWins,
                cx,
            )
            .expect("prefetch starts")
            .complete_success("prefetched".to_string(), cx);
    });
    cx.run_until_parked();

    let fetches = Fetches::default();
    let view = mount(cx, "prefetched", TTL, &fetches);

    assert_eq!(fetches.count(), 0);
    let data = view.read_with(cx, |view, cx| view.entity.read(cx).data().cloned());
    assert_eq!(data.as_deref(), Some("prefetched"));
}

#[gpui::test]
fn set_query_data_is_readable_with_no_view_mounted(cx: &mut TestAppContext) {
    setup_query_client(cx);
    with_client(cx, |client, cx| {
        client.set_query_data::<String, QueryError>("primed", "value".to_string(), cx);
    });
    cx.run_until_parked();

    assert_eq!(cached(cx, "primed").as_deref(), Some("value"));
}

#[cfg(feature = "persist")]
#[gpui::test]
fn a_mount_after_hydration_does_not_fetch(cx: &mut TestAppContext) {
    use crate::client::{PersistFilter, PersistSnapshot, PersistedEntry, hydrate_with_snapshot};

    setup_query_client(cx);
    let mut snapshot = PersistSnapshot::new();
    snapshot.entries.insert(
        QueryKey::from("hydrated").to_path(),
        PersistedEntry {
            value: serde_json::json!("from disk"),
            cached_at: crate::client::current_time_ms(),
            cache_policy: TTL,
            meta: None,
        },
    );
    with_client(cx, |client, cx| {
        client.register_deserializer::<String, QueryError>(|value| {
            value.as_str().map(str::to_string)
        });
        hydrate_with_snapshot(client, &snapshot, &PersistFilter::All, Duration::ZERO, cx)
            .expect("snapshot version matches");
    });
    cx.run_until_parked();

    let fetches = Fetches::default();
    let _view = mount(cx, "hydrated", TTL, &fetches);

    assert_eq!(fetches.count(), 0);
    assert_eq!(cached(cx, "hydrated").as_deref(), Some("from disk"));
}

#[gpui::test]
fn gc_keeps_a_query_that_a_view_is_showing(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let fetches = Fetches::default();
    let first = mount(cx, "on_screen", TTL, &fetches);
    with_client(cx, |client, cx| {
        client.gc_with_time(crate::client::current_time_ms() + 86_400_000, cx);
    });
    cx.run_until_parked();

    let second = mount(cx, "on_screen", TTL, &fetches);

    let (first, second) = cx.update(|cx| {
        (
            first.read(cx).entity.clone(),
            second.read(cx).entity.clone(),
        )
    });
    assert_eq!(first, second);
    with_client(cx, |client, cx| {
        client.invalidate_queries(&QueryKeyFilter::All, cx);
        assert!(
            !first
                .read(cx)
                .is_cache_fresh(crate::client::current_time_ms())
        );
    });
}

#[gpui::test]
fn a_fetch_finishes_into_the_cache_after_its_view_closes(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let gate = Gate::new();
    let executor = cx.executor();
    let view = cx.new(|cx| {
        let gate = gate.clone();
        let (entity, _subscription) = use_query(
            QueryOptions::new("closing").cache_policy(TTL),
            move |_signal| {
                let (gate, executor) = (gate.clone(), executor.clone());
                async move {
                    gate.wait(&executor).await;
                    Ok("late".to_string())
                }
            },
            cx,
        );
        View {
            entity,
            _subscription,
        }
    });
    cx.run_until_parked();
    unmount(cx, view);

    let fetches = Fetches::default();
    let reopened = mount(cx, "closing", TTL, &fetches);
    gate.release();
    cx.executor().advance_clock(Duration::from_millis(5));
    cx.run_until_parked();

    assert_eq!(fetches.count(), 0);
    let data = reopened.read_with(cx, |view, cx| view.entity.read(cx).data().cloned());
    assert_eq!(data.as_deref(), Some("late"));
}

#[gpui::test]
fn a_signal_fetch_finishes_into_the_cache_after_its_view_closes(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let gate = Gate::new();
    let executor = cx.executor();
    let view = cx.new(|cx| {
        let (entity, _subscription) =
            use_query_manual(QueryKey::from("signal"), TTL, RequestPolicy::LatestWins, cx);
        View {
            entity,
            _subscription,
        }
    });
    view.update(cx, |view, cx| {
        let gate = gate.clone();
        fetch_query_with_signal(
            &view.entity,
            move |_signal| async move {
                gate.wait(&executor).await;
                Ok("late".to_string())
            },
            cx,
        );
    });
    cx.run_until_parked();
    unmount(cx, view);

    let fetches = Fetches::default();
    let reopened = mount(cx, "signal", TTL, &fetches);
    gate.release();
    cx.executor().advance_clock(Duration::from_millis(5));
    cx.run_until_parked();

    assert_eq!(fetches.count(), 0);
    let data = reopened.read_with(cx, |view, cx| view.entity.read(cx).data().cloned());
    assert_eq!(data.as_deref(), Some("late"));
}

#[gpui::test]
fn a_mount_fetches_when_a_prefetch_was_dropped_unfinished(cx: &mut TestAppContext) {
    setup_query_client(cx);
    with_client(cx, |client, cx| {
        drop(client.prepare_prefetch_query::<String, QueryError>(
            "abandoned",
            TTL,
            RequestPolicy::LatestWins,
            cx,
        ));
    });
    cx.run_until_parked();

    let fetches = Fetches::default();
    let _view = mount(cx, "abandoned", TTL, &fetches);

    assert_eq!(fetches.count(), 1);
    assert_eq!(cached(cx, "abandoned").as_deref(), Some("fetch 1"));
}

#[gpui::test]
fn a_mount_fetches_when_a_hand_driven_load_died_with_its_view(cx: &mut TestAppContext) {
    setup_query_client(cx);
    with_client(cx, |client, cx| {
        let key = QueryKey::from("hand_driven");
        let entity = client.resource::<String, QueryError>(key.clone(), cx);
        let request_id = client.next_request_id_for_key::<String, QueryError>(&key);
        entity.update(cx, |resource, _| {
            let _ = resource.begin_request_with_id(request_id, 1_000, QueryFetchMode::Normal);
        });
    });
    cx.run_until_parked();

    let fetches = Fetches::default();
    let _view = mount(cx, "hand_driven", TTL, &fetches);

    assert_eq!(fetches.count(), 1);
}

#[gpui::test]
fn a_no_store_response_is_not_reused_after_its_view_closes(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let fetches = Fetches::default();
    let view = mount_with_server_policy(cx, "no_store", CachePolicy::NoCache, &fetches);
    unmount(cx, view);

    let reopened = mount_with_server_policy(cx, "no_store", CachePolicy::NoCache, &fetches);

    assert_eq!(fetches.count(), 2);
    let data = reopened.read_with(cx, |view, cx| view.entity.read(cx).data().cloned());
    assert_eq!(data.as_deref(), Some("fetch 2"));
}

#[gpui::test]
fn a_server_ttl_outlives_a_remount_with_the_same_options(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let server_policy = CachePolicy::Ttl { ttl_ms: 5_000 };
    let fetches = Fetches::default();
    let view = mount_with_server_policy(cx, "server_ttl", server_policy, &fetches);
    unmount(cx, view);

    let reopened = mount_with_server_policy(cx, "server_ttl", server_policy, &fetches);

    assert_eq!(fetches.count(), 1);
    let policy = reopened.read_with(cx, |view, cx| view.entity.read(cx).cache_policy());
    assert_eq!(policy, server_policy);
}

#[gpui::test]
fn a_no_cache_query_is_dropped_with_its_view(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let fetches = Fetches::default();
    let view = mount(cx, "uncached", CachePolicy::NoCache, &fetches);
    let weak = view.read_with(cx, |view, _| view.entity.downgrade());
    unmount(cx, view);

    assert!(weak.upgrade().is_none());
}

#[gpui::test]
fn the_gc_timer_releases_unused_queries_and_keeps_used_ones(cx: &mut TestAppContext) {
    setup_query_client_with_gc(cx, 1_000);
    let fetches = Fetches::default();
    let used = mount(cx, "used", TTL, &fetches);
    let unused = mount(cx, "unused", TTL, &fetches);
    let weak = unused.read_with(cx, |view, _| view.entity.downgrade());
    unmount(cx, unused);
    age_every_entry(cx);
    assert!(weak.upgrade().is_some());

    cx.executor().advance_clock(Duration::from_millis(1_001));
    cx.run_until_parked();

    assert!(weak.upgrade().is_none());
    let used = used.read_with(cx, |view, _| view.entity.clone());
    let tracked = with_client(cx, |client, _| {
        client.query::<String, QueryError>(&QueryKey::from("used"))
    });
    assert_eq!(tracked, Some(used));
}

#[gpui::test]
fn the_gc_timer_starts_again_for_queries_made_after_it_stopped(cx: &mut TestAppContext) {
    setup_query_client_with_gc(cx, 1_000);
    for _ in 0..2 {
        with_client(cx, |client, cx| {
            client.set_query_data::<String, QueryError>("again", "value".to_string(), cx);
        });
        age_every_entry(cx);
        cx.executor().advance_clock(Duration::from_millis(1_001));
        cx.run_until_parked();
        assert_eq!(cached(cx, "again"), None);
    }
}

#[gpui::test]
fn a_fresh_page_list_is_reused_and_a_stale_one_restarts(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let fetches = Fetches::default();
    let view = mount_list(cx, "pages", &fetches);
    unmount(cx, view);

    let reopened = mount_list(cx, "pages", &fetches);
    assert_eq!(fetches.count(), 1);
    unmount(cx, reopened);

    with_client(cx, |client, cx| {
        client.invalidate_queries(&QueryKeyFilter::All, cx);
    });
    let restarted = mount_list(cx, "pages", &fetches);

    assert_eq!(fetches.count(), 2);
    let page = restarted.read_with(cx, |view, cx| view.entity.read(cx).first_page().cloned());
    assert_eq!(page.as_deref(), Some("page 2"));
}

fn retaining_bucket(max_entries: usize) -> QueryBucket<String, QueryError> {
    let mut bucket = QueryBucket::with_retention(true);
    bucket.inner.max_entries = max_entries;
    bucket
}

fn bulk_key(index: usize) -> QueryKey {
    QueryKey::from(format!("bulk {index}"))
}

fn insert_completed(
    bucket: &mut QueryBucket<String, QueryError>,
    index: usize,
    cx: &mut gpui::App,
) -> Entity<QueryResource<String, QueryError>> {
    let entity = bucket.get_or_create(bulk_key(index), TTL, RequestPolicy::LatestWins, cx);
    entity.update(cx, |resource, _| {
        resource.apply_success("data".to_string(), 1_000 + index as u64)
    });
    entity
}

#[gpui::test]
fn a_full_bucket_evicts_a_batch_of_the_oldest_unused_entries(cx: &mut TestAppContext) {
    let mut bucket = retaining_bucket(640);
    for index in 0..641 {
        cx.update(|cx| drop(insert_completed(&mut bucket, index, cx)));
    }

    assert_eq!(bucket.inner.entries.len(), 631);
    for (index, expected) in [(0, false), (9, false), (10, true), (640, true)] {
        let key = bulk_key(index);
        assert_eq!(bucket.inner.entries.contains_key(&key), expected);
    }
}

#[gpui::test]
fn a_full_bucket_evicts_unused_entries_before_older_used_ones(cx: &mut TestAppContext) {
    let mut bucket = retaining_bucket(3);
    let _used = cx.update(|cx| insert_completed(&mut bucket, 0, cx));
    for index in 1..4 {
        cx.update(|cx| drop(insert_completed(&mut bucket, index, cx)));
    }

    let tracked = |index: usize| bucket.inner.entries.contains_key(&bulk_key(index));
    assert!(tracked(0));
    assert!(!tracked(1));
    assert!(tracked(2) && tracked(3));
}
