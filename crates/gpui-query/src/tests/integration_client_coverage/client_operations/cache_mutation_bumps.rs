use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use gpui::{AppContext as _, BorrowAppContext as _, Entity, TestAppContext};

use crate::client::{
    PersistError, PersistHandle, PersistOptions, PersistSnapshot, Persister, QueryClient,
};
use crate::core::{QueryError, QueryKey, QueryKeyFilter, QueryResource};
use crate::hook::{fetch_query_with_signal, use_query_manual};
use crate::tests::test_support::*;

#[derive(Default, Clone)]
struct RecordingPersister {
    last_saved: Arc<StdMutex<Option<PersistSnapshot>>>,
    save_count: Arc<StdMutex<u32>>,
}

impl Persister for RecordingPersister {
    async fn load(&self) -> Result<PersistSnapshot, PersistError> {
        Ok(PersistSnapshot {
            entries: Default::default(),
            version: crate::client::PERSIST_VERSION,
        })
    }

    async fn save(&self, snapshot: &PersistSnapshot) -> Result<(), PersistError> {
        *self.save_count.lock().unwrap() += 1;
        *self.last_saved.lock().unwrap() = Some(snapshot.clone());
        Ok(())
    }
}

fn zero_debounce() -> PersistOptions {
    PersistOptions {
        debounce: Duration::ZERO,
        ..PersistOptions::default()
    }
}

#[gpui::test]
fn c1_persist_fetch_query_with_signal_success_saves(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let persister = RecordingPersister::default();
    let captured = persister.last_saved.clone();
    struct H {
        entity: Entity<QueryResource<String, QueryError>>,
        _handle: PersistHandle,
    }
    let harness = cx.new(|cx| {
        let _handle = cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_serializer::<String, QueryError>(|v| {
                serde_json::to_value(v).expect("serialize")
            });
            client.persist_with(persister.clone(), zero_debounce(), cx)
        });
        let (entity, _sub) = use_query_manual::<String, QueryError, _>(
            QueryKey::from("c1-signal-persist"),
            crate::core::CachePolicy::NoCache,
            crate::core::RequestPolicy::LatestWins,
            cx,
        );
        H { entity, _handle }
    });
    harness.update(cx, |this, cx| {
        fetch_query_with_signal(
            &this.entity,
            |_signal| async move { Ok::<_, QueryError>("signal-value".to_string()) },
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let resource = harness.read(cx).entity.read(cx);
        assert_eq!(resource.status(), crate::core::QueryStatus::Success);
        assert_eq!(resource.data(), Some(&"signal-value".to_string()));
    });
    let saved = captured
        .lock()
        .unwrap()
        .clone()
        .expect("fetch_query_with_signal success must schedule a save");
    let entry = saved
        .entries
        .get("c1-signal-persist")
        .expect("saved snapshot should include the signal-fetched entry");
    assert_eq!(entry.value, serde_json::json!("signal-value"));
}

#[gpui::test]
fn c1_persist_reset_queries_flushes_removal(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let persister = RecordingPersister::default();
    let captured = persister.last_saved.clone();
    let save_count = persister.save_count.clone();
    struct H {
        entity: Entity<QueryResource<String, QueryError>>,
        _handle: PersistHandle,
    }
    let harness = cx.new(|cx| {
        let (handle, entity) = cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_serializer::<String, QueryError>(|v| {
                serde_json::to_value(v).expect("serialize")
            });
            let handle = client.persist_with(persister.clone(), zero_debounce(), cx);
            let entity =
                client.resource::<String, QueryError>(QueryKey::from("c1-reset-persist"), cx);
            (handle, entity)
        });
        H {
            entity,
            _handle: handle,
        }
    });
    cx.update(|cx| {
        let entity = harness.read(cx).entity.clone();
        entity.update(cx, |r, _| {
            r.apply_success("v1".to_string(), crate::client::current_time_ms())
        });
        cx.update_global::<QueryClient, _>(|_client, cx| {
            cx.default_global::<crate::client::CacheMutation>();
        });
    });
    cx.run_until_parked();
    let first_saved = captured
        .lock()
        .unwrap()
        .clone()
        .expect("seeding a Success entry must schedule the first save");
    assert!(
        first_saved.entries.contains_key("c1-reset-persist"),
        "precondition: saved snapshot should contain the key"
    );
    let saves_before_reset = *save_count.lock().unwrap();
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.reset_queries(
                &QueryKeyFilter::Exact(&QueryKey::from("c1-reset-persist")),
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(
        *save_count.lock().unwrap() > saves_before_reset,
        "reset_queries must schedule a flush"
    );
    let saved = captured
        .lock()
        .unwrap()
        .clone()
        .expect("reset flush must save a snapshot");
    assert!(
        !saved.entries.contains_key("c1-reset-persist"),
        "reset flush snapshot must no longer contain the key: {:?}",
        saved.entries.keys().collect::<Vec<_>>()
    );
    let _ = harness;
}
