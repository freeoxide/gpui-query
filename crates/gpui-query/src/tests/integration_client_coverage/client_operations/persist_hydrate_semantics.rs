use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui::{AppContext as _, BorrowAppContext as _, Entity, TestAppContext};

use crate::client::{
    CacheMutation, PersistFilter, PersistHandle, PersistOptions, PersistSnapshot, PersistedEntry,
    Persister, QueryClient, hydrate_with_snapshot,
};
use crate::core::{CachePolicy, QueryError, QueryFetchMode, QueryKey, QueryResource, QueryStatus};
use crate::hook::{QueryOptions, use_query};
use crate::tests::test_support::*;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Default)]
struct RecordingPersister {
    attempts: Arc<AtomicUsize>,
    saved: Arc<StdMutex<Option<PersistSnapshot>>>,
}

impl RecordingPersister {
    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    fn saved_snapshot(&self) -> Option<PersistSnapshot> {
        self.saved.lock().unwrap().clone()
    }
}

impl Persister for RecordingPersister {
    async fn load(&self) -> Result<PersistSnapshot, crate::client::PersistError> {
        Ok(PersistSnapshot::new())
    }

    async fn save(&self, snapshot: &PersistSnapshot) -> Result<(), crate::client::PersistError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        *self.saved.lock().unwrap() = Some(snapshot.clone());
        Ok(())
    }
}

fn ser_string(s: &String) -> serde_json::Value {
    serde_json::to_value(s).expect("serialize")
}

fn persisted_entry(
    value: serde_json::Value,
    cached_at: u64,
    policy: CachePolicy,
    meta: Option<serde_json::Value>,
) -> PersistedEntry {
    PersistedEntry {
        value,
        cached_at,
        cache_policy: policy,
        meta,
    }
}

fn snapshot_with(key: &str, entry: PersistedEntry) -> PersistSnapshot {
    let mut snapshot = PersistSnapshot::new();
    snapshot.entries.insert(key.to_string(), entry);
    snapshot
}

fn held_string_resource(
    cx: &mut TestAppContext,
    key: &str,
) -> Entity<QueryResource<String, QueryError>> {
    let key = QueryKey::from(key);
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.resource::<String, QueryError>(key, cx)
        })
    })
}

fn register_string_deserializer(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.register_deserializer::<String, QueryError>(|v| {
                v.as_str().map(ToString::to_string)
            });
        });
    });
}

fn hydrate_snapshot(
    cx: &mut TestAppContext,
    snapshot: &PersistSnapshot,
    max_age: Duration,
) -> Result<(), crate::client::PersistError> {
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            hydrate_with_snapshot(client, snapshot, &PersistFilter::All, max_age, cx)
        })
    })
}

fn zero_debounce() -> PersistOptions {
    PersistOptions {
        debounce: Duration::ZERO,
        ..PersistOptions::default()
    }
}

#[gpui::test]
fn hydrated_fresh_entry_is_cache_hit_on_mount_without_fetching(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let now = crate::client::current_time_ms();
    let policy = CachePolicy::Ttl { ttl_ms: 3_600_000 };
    let snapshot = snapshot_with(
        "cold_start",
        persisted_entry(
            serde_json::json!("disk"),
            now.saturating_sub(1_000),
            policy,
            None,
        ),
    );
    register_string_deserializer(cx);
    let _held = held_string_resource(cx, "cold_start");
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    let fetch_count = Arc::new(AtomicUsize::new(0));
    let fetch_count_for_fetcher = fetch_count.clone();
    struct H {
        entity: Entity<QueryResource<String, QueryError>>,
        _sub: gpui::Subscription,
    }
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("cold_start").cache_policy(policy),
            move |_signal| {
                let counter = fetch_count_for_fetcher.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, QueryError>("network".to_string())
                }
            },
            cx,
        );
        H { entity, _sub }
    });

    cx.run_until_parked();
    assert_eq!(
        fetch_count.load(Ordering::SeqCst),
        0,
        "a fresh hydrated entry must be a cache hit on mount"
    );
    cx.update(|cx| {
        let resource = harness.read(cx).entity.read(cx);
        assert_eq!(resource.data(), Some(&"disk".to_string()));
        assert_eq!(resource.status(), QueryStatus::Success);
    });
}

#[gpui::test]
fn hydrate_restores_success_timestamp_policy_and_meta_for_collection(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let now = crate::client::current_time_ms();
    let cached_at = now.saturating_sub(5_000);
    let policy = CachePolicy::Ttl { ttl_ms: 123_456 };
    let meta = serde_json::json!({"etag": "v1"});
    let snapshot = snapshot_with(
        "restore_key",
        persisted_entry(
            serde_json::json!("disk"),
            cached_at,
            policy,
            Some(meta.clone()),
        ),
    );
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.register_serializer::<String, QueryError>(ser_string);
            client.register_deserializer::<String, QueryError>(|v| {
                v.as_str().map(ToString::to_string)
            });
        });
    });
    let entity = held_string_resource(cx, "restore_key");
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.update(|cx| {
        let resource = entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Success);
        assert!(!resource.is_pending(), "hydrated data must not be pending");
        assert_eq!(resource.data(), Some(&"disk".to_string()));
        assert_eq!(resource.cache_policy(), policy);
        assert_eq!(resource.last_updated_at_ms(), Some(cached_at));
        assert_eq!(resource.cache_age_ms(now), Some(5_000));
        assert!(resource.is_cache_fresh(now));
    });

    let collected = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.collect_persist_snapshot(&PersistFilter::All, DAY, cx)
        })
    });
    let entry = collected
        .entries
        .get("restore_key")
        .expect("the hydrated entry must still be collected");
    assert_eq!(entry.value, serde_json::json!("disk"));
    assert_eq!(entry.cached_at, cached_at);
    assert_eq!(entry.cache_policy, policy);
    assert_eq!(entry.meta, Some(meta));
}

#[gpui::test]
fn hydrate_no_cache_entry_primes_data_without_becoming_fresh(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let now = crate::client::current_time_ms();
    let snapshot = snapshot_with(
        "no_cache_key",
        persisted_entry(serde_json::json!("disk"), now, CachePolicy::NoCache, None),
    );
    register_string_deserializer(cx);
    let entity = held_string_resource(cx, "no_cache_key");
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.update(|cx| {
        let resource = entity.read(cx);
        assert_eq!(resource.data(), Some(&"disk".to_string()));
        assert_eq!(resource.status(), QueryStatus::Success);
        assert_eq!(resource.cache_policy(), CachePolicy::NoCache);
        assert!(!resource.is_cache_fresh(now));
    });
}

#[gpui::test]
fn hydrate_schedules_no_save_and_bumps_no_cache_mutation(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let persister = RecordingPersister::default();
    let (handle, entity) = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_serializer::<String, QueryError>(ser_string);
            client.register_deserializer::<String, QueryError>(|v| {
                v.as_str().map(ToString::to_string)
            });
            let handle = client.persist_with(
                persister.clone(),
                PersistOptions {
                    debounce: Duration::from_millis(50),
                    ..PersistOptions::default()
                },
                cx,
            );
            let entity = client.resource::<String, QueryError>(QueryKey::from("quiet_key"), cx);
            (handle, entity)
        })
    });
    let _handle: PersistHandle = handle;

    let bumps = Arc::new(AtomicUsize::new(0));
    let bumps_for_observer = bumps.clone();
    let _mutation_observer = cx.update(|cx| {
        cx.observe_global::<CacheMutation>(move |_cx| {
            bumps_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });

    let now = crate::client::current_time_ms();
    let snapshot = snapshot_with(
        "quiet_key",
        persisted_entry(serde_json::json!("disk"), now, CachePolicy::default(), None),
    );
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.background_executor
        .advance_clock(Duration::from_millis(51));
    cx.run_until_parked();

    assert_eq!(
        bumps.load(Ordering::SeqCst),
        0,
        "priming from disk must not bump CacheMutation"
    );
    assert_eq!(
        persister.attempts(),
        0,
        "hydration must not schedule a save"
    );
    cx.update(|cx| {
        assert_eq!(
            entity.read(cx).data(),
            Some(&"disk".to_string()),
            "the hydrated value must still be primed"
        );
    });
}

#[gpui::test]
fn first_flush_after_hydrate_keeps_hydrated_entry_in_saved_snapshot(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let persister = RecordingPersister::default();
    let (_handle, hydrated, unrelated) = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_serializer::<String, QueryError>(ser_string);
            client.register_deserializer::<String, QueryError>(|v| {
                v.as_str().map(ToString::to_string)
            });
            let handle = client.persist_with(persister.clone(), zero_debounce(), cx);
            let hydrated =
                client.resource::<String, QueryError>(QueryKey::from("hydrated_keep"), cx);
            let unrelated = client.resource::<String, QueryError>(QueryKey::from("unrelated"), cx);
            unrelated.update(cx, |r, _| {
                r.apply_success("other".to_string(), crate::client::current_time_ms())
            });
            (handle, hydrated, unrelated)
        })
    });
    let meta = serde_json::json!({"etag": "keep-me"});
    let snapshot = snapshot_with(
        "hydrated_keep",
        persisted_entry(
            serde_json::json!("disk"),
            crate::client::current_time_ms(),
            CachePolicy::default(),
            Some(meta.clone()),
        ),
    );
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>("unrelated", "other".to_string(), cx);
        });
    });
    cx.run_until_parked();

    let saved = persister
        .saved_snapshot()
        .expect("the unrelated flush must save");
    assert_eq!(
        saved.entries.get("hydrated_keep").map(|e| &e.value),
        Some(&serde_json::json!("disk")),
        "the first flush after hydrate must keep the hydrated entry: {:?}",
        saved.entries.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        saved
            .entries
            .get("hydrated_keep")
            .and_then(|e| e.meta.as_ref()),
        Some(&meta)
    );
    assert!(saved.entries.contains_key("unrelated"));
    let _ = hydrated;
    let _ = unrelated;
}

#[gpui::test]
fn hydrate_skips_loading_resource_and_fetch_completion_lands(cx: &mut TestAppContext) {
    setup_query_client(cx);
    register_string_deserializer(cx);
    let entity = held_string_resource(cx, "loading_key");
    let request_id = cx
        .update(|cx| {
            cx.update_global::<QueryClient, _>(|client, _cx| {
                client.next_request_id_for_key::<String, QueryError>(&QueryKey::from("loading_key"))
            })
        })
        .expect("request id minted");
    cx.update(|cx| {
        entity.update(cx, |r, _| {
            let _ = r.begin_request_with_id(
                Some(request_id),
                crate::client::current_time_ms(),
                QueryFetchMode::Force,
            );
        });
    });
    cx.update(|cx| {
        assert_eq!(entity.read(cx).status(), QueryStatus::LoadingEmpty);
    });

    let snapshot = snapshot_with(
        "loading_key",
        persisted_entry(
            serde_json::json!("disk"),
            crate::client::current_time_ms(),
            CachePolicy::default(),
            None,
        ),
    );
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.update(|cx| {
        let resource = entity.read(cx);
        assert_eq!(
            resource.status(),
            QueryStatus::LoadingEmpty,
            "hydrate must not touch a loading resource"
        );
        assert_eq!(resource.data(), None);
    });

    cx.update(|cx| {
        entity.update(cx, |r, _| {
            assert!(r.complete_current_success(
                request_id,
                "fetched".to_string(),
                crate::client::current_time_ms()
            ));
        });
    });
    cx.update(|cx| {
        let resource = entity.read(cx);
        assert_eq!(resource.data(), Some(&"fetched".to_string()));
        assert_eq!(resource.status(), QueryStatus::Success);
    });
}

#[gpui::test]
fn hydrate_keeps_newer_in_memory_data(cx: &mut TestAppContext) {
    setup_query_client(cx);
    register_string_deserializer(cx);
    let entity = held_string_resource(cx, "newer_key");
    let now = crate::client::current_time_ms();
    cx.update(|cx| {
        entity.update(cx, |r, _| r.apply_success("memory".to_string(), now));
    });

    let snapshot = snapshot_with(
        "newer_key",
        persisted_entry(
            serde_json::json!("disk"),
            now.saturating_sub(60_000),
            CachePolicy::default(),
            None,
        ),
    );
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.update(|cx| {
        let resource = entity.read(cx);
        assert_eq!(resource.data(), Some(&"memory".to_string()));
        assert_eq!(resource.last_updated_at_ms(), Some(now));
        assert_eq!(resource.status(), QueryStatus::Success);
    });
}

#[gpui::test]
fn hydrate_breaks_after_first_decoding_deserializer(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let key = QueryKey::from("number_key");
    let held = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_deserializer::<u64, QueryError>(serde_json::Value::as_u64);
            client.register_deserializer::<i64, QueryError>(serde_json::Value::as_i64);
            client.resource::<u64, QueryError>(key.clone(), cx)
        })
    });

    let snapshot = snapshot_with(
        "number_key",
        persisted_entry(
            serde_json::json!(42),
            crate::client::current_time_ms(),
            CachePolicy::default(),
            None,
        ),
    );
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.update(|cx| {
        assert_eq!(
            held.read(cx).data(),
            Some(&42_u64),
            "the first deserializer must prime its bucket"
        );
    });
    let second_bucket_entry = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.next_request_id_for_key::<i64, QueryError>(&key)
        })
    });
    assert_eq!(
        second_bucket_entry, None,
        "the second deserializer must not prime a foreign bucket entry"
    );
    assert!(cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.query::<i64, QueryError>(&key).is_none()
        })
    }));
}

fn held_u64_resource_with_number_deserializers(
    cx: &mut TestAppContext,
    key: &str,
) -> Entity<QueryResource<u64, QueryError>> {
    let key = QueryKey::from(key);
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_deserializer::<u64, QueryError>(serde_json::Value::as_u64);
            client.register_deserializer::<i64, QueryError>(serde_json::Value::as_i64);
            client.resource::<u64, QueryError>(key, cx)
        })
    })
}

fn assert_no_i64_bucket_entry(cx: &mut TestAppContext, key: &QueryKey) {
    let second_bucket_entry = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.next_request_id_for_key::<i64, QueryError>(key)
        })
    });
    assert_eq!(
        second_bucket_entry, None,
        "a decoded entry must not create a foreign bucket entry"
    );
    assert!(cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.query::<i64, QueryError>(key).is_none()
        })
    }));
}

#[gpui::test]
fn hydrate_decode_is_terminal_when_first_resource_already_holds_data(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let key = QueryKey::from("number_held_key");
    let held = held_u64_resource_with_number_deserializers(cx, "number_held_key");
    cx.update(|cx| {
        held.update(cx, |r, _| {
            r.apply_success(7_u64, crate::client::current_time_ms())
        });
    });

    let snapshot = snapshot_with(
        "number_held_key",
        persisted_entry(
            serde_json::json!(42),
            crate::client::current_time_ms(),
            CachePolicy::default(),
            None,
        ),
    );
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.update(|cx| {
        assert_eq!(
            held.read(cx).data(),
            Some(&7_u64),
            "in-memory data must be kept over the persisted value"
        );
    });
    assert_no_i64_bucket_entry(cx, &key);
}

#[gpui::test]
fn hydrate_decode_is_terminal_when_first_resource_is_loading(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let key = QueryKey::from("number_loading_key");
    let held = held_u64_resource_with_number_deserializers(cx, "number_loading_key");
    let request_id = cx
        .update(|cx| {
            cx.update_global::<QueryClient, _>(|client, _cx| {
                client.next_request_id_for_key::<u64, QueryError>(&key)
            })
        })
        .expect("request id minted");
    cx.update(|cx| {
        held.update(cx, |r, _| {
            let _ = r.begin_request_with_id(
                Some(request_id),
                crate::client::current_time_ms(),
                QueryFetchMode::Force,
            );
        });
    });
    cx.update(|cx| {
        assert_eq!(held.read(cx).status(), QueryStatus::LoadingEmpty);
    });

    let snapshot = snapshot_with(
        "number_loading_key",
        persisted_entry(
            serde_json::json!(42),
            crate::client::current_time_ms(),
            CachePolicy::default(),
            None,
        ),
    );
    hydrate_snapshot(cx, &snapshot, DAY).expect("hydrate succeeds");

    cx.update(|cx| {
        let resource = held.read(cx);
        assert_eq!(resource.status(), QueryStatus::LoadingEmpty);
        assert_eq!(resource.data(), None);
        assert_eq!(resource.active_request_id(), Some(request_id));
    });
    assert_no_i64_bucket_entry(cx, &key);
}

#[gpui::test]
fn huge_max_age_collects_entry_cached_one_second_ago(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let now = crate::client::current_time_ms();
    let entity = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_serializer::<String, QueryError>(ser_string);
            let entity =
                client.resource::<String, QueryError>(QueryKey::from("huge_age_collect"), cx);
            entity.update(cx, |r, _| {
                r.apply_success("v".to_string(), now.saturating_sub(1_000))
            });
            entity
        })
    });

    let huge = Duration::from_millis(u64::MAX).saturating_add(Duration::from_millis(5));
    let collected = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.collect_persist_snapshot(&PersistFilter::All, huge, cx)
        })
    });
    assert!(
        collected.entries.contains_key("huge_age_collect"),
        "a max_age above u64::MAX ms must saturate instead of wrapping to 4ms"
    );
    let _ = entity;
}

#[gpui::test]
fn huge_max_age_hydrates_entry_cached_one_second_ago(cx: &mut TestAppContext) {
    setup_query_client(cx);
    register_string_deserializer(cx);
    let entity = held_string_resource(cx, "huge_age_hydrate");
    let now = crate::client::current_time_ms();
    let snapshot = snapshot_with(
        "huge_age_hydrate",
        persisted_entry(
            serde_json::json!("disk"),
            now.saturating_sub(1_000),
            CachePolicy::default(),
            None,
        ),
    );

    let huge = Duration::from_millis(u64::MAX).saturating_add(Duration::from_millis(5));
    hydrate_snapshot(cx, &snapshot, huge).expect("hydrate succeeds");

    cx.update(|cx| {
        assert_eq!(
            entity.read(cx).data(),
            Some(&"disk".to_string()),
            "a max_age above u64::MAX ms must saturate instead of wrapping to 4ms"
        );
    });
}
