use std::future::Future;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Poll, Waker};
use std::time::Duration;

use gpui::{BorrowAppContext as _, Entity, TestAppContext};

use crate::client::{
    CacheMutation, PersistError, PersistHandle, PersistOptions, PersistSnapshot, Persister,
    QueryClient,
};
use crate::core::{QueryError, QueryKey, QueryKeyFilter, QueryResource};
use crate::tests::test_support::*;

#[derive(Clone, Default)]
struct SaveGate {
    inner: Arc<StdMutex<SaveGateInner>>,
}

#[derive(Default)]
struct SaveGateInner {
    released: bool,
    wakers: Vec<Waker>,
}

impl SaveGate {
    fn release(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.released = true;
        for waker in inner.wakers.drain(..) {
            waker.wake();
        }
    }

    fn wait(&self) -> impl Future<Output = ()> + Send {
        let inner = self.inner.clone();
        async move {
            std::future::poll_fn(move |cx| {
                let mut guard = inner.lock().unwrap();
                if guard.released {
                    return Poll::Ready(());
                }
                if !guard.wakers.iter().any(|w| w.will_wake(cx.waker())) {
                    guard.wakers.push(cx.waker().clone());
                }
                Poll::Pending
            })
            .await
        }
    }
}

#[derive(Clone, Default)]
struct RecordingPersister {
    attempts: Arc<AtomicUsize>,
    saved: Arc<StdMutex<Option<PersistSnapshot>>>,
    fail_remaining: Arc<StdMutex<usize>>,
    always_fail: Arc<AtomicBool>,
    gate: Option<Arc<SaveGate>>,
}

impl RecordingPersister {
    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    fn saved_snapshot(&self) -> Option<PersistSnapshot> {
        self.saved.lock().unwrap().clone()
    }

    fn fail_next(&self, count: usize) {
        *self.fail_remaining.lock().unwrap() = count;
    }

    fn set_always_fail(&self, value: bool) {
        self.always_fail.store(value, Ordering::SeqCst);
    }
}

impl Persister for RecordingPersister {
    async fn load(&self) -> Result<PersistSnapshot, PersistError> {
        Ok(PersistSnapshot::new())
    }

    async fn save(&self, snapshot: &PersistSnapshot) -> Result<(), PersistError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if let Some(gate) = &self.gate {
            gate.wait().await;
        }
        let fail = {
            let mut remaining = self.fail_remaining.lock().unwrap();
            if *remaining > 0 {
                *remaining -= 1;
                true
            } else {
                false
            }
        };
        if fail || self.always_fail.load(Ordering::SeqCst) {
            return Err(PersistError::Permission(
                "save blocked token= supersecretvalue".to_string(),
            ));
        }
        *self.saved.lock().unwrap() = Some(snapshot.clone());
        Ok(())
    }
}

fn ser_string(s: &String) -> serde_json::Value {
    serde_json::to_value(s).expect("serialize")
}

fn zero_debounce() -> PersistOptions {
    PersistOptions {
        debounce: Duration::ZERO,
        ..PersistOptions::default()
    }
}

fn setup_driver(
    cx: &mut TestAppContext,
    persister: RecordingPersister,
    key: &str,
) -> (PersistHandle, Entity<QueryResource<String, QueryError>>) {
    setup_query_client(cx);
    let key = key.to_string();
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_serializer::<String, QueryError>(ser_string);
            let handle = client.persist_with(persister.clone(), zero_debounce(), cx);
            let entity = client.resource::<String, QueryError>(QueryKey::from(key.as_str()), cx);
            entity.update(cx, |r, _| {
                r.apply_success("v1".to_string(), crate::client::current_time_ms())
            });
            (handle, entity)
        })
    })
}

fn set_value(cx: &mut TestAppContext, key: &str, value: &str) {
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>(key, value.to_string(), cx);
        });
    });
}

fn bump_cache_mutation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|_client, cx| {
            cx.default_global::<CacheMutation>();
        });
    });
}

#[gpui::test]
fn persist_retry_after_one_failure_saves_without_further_mutation(cx: &mut TestAppContext) {
    let persister = RecordingPersister::default();
    persister.fail_next(1);
    let (_handle, _entity) = setup_driver(cx, persister.clone(), "retry_key");

    set_value(cx, "retry_key", "v1");
    cx.run_until_parked();
    assert_eq!(persister.attempts(), 1, "the first save must be attempted");

    cx.background_executor
        .advance_clock(Duration::from_millis(999));
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        1,
        "the retry must wait out the 1s backoff"
    );

    cx.background_executor
        .advance_clock(Duration::from_millis(2));
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        2,
        "the failed save must be retried after the backoff with no new mutation"
    );
    let saved = persister
        .saved_snapshot()
        .expect("the retry save must succeed");
    assert_eq!(
        saved.entries.get("retry_key").map(|e| &e.value),
        Some(&serde_json::json!("v1"))
    );
}

#[gpui::test]
fn persist_retry_after_two_failures_saves_on_third_attempt(cx: &mut TestAppContext) {
    let persister = RecordingPersister::default();
    persister.fail_next(2);
    let (_handle, _entity) = setup_driver(cx, persister.clone(), "retry_key");

    set_value(cx, "retry_key", "v1");
    cx.run_until_parked();
    assert_eq!(persister.attempts(), 1);

    cx.background_executor
        .advance_clock(Duration::from_millis(1_001));
    cx.run_until_parked();
    assert_eq!(persister.attempts(), 2, "the first retry runs after 1s");

    cx.background_executor
        .advance_clock(Duration::from_millis(1_998));
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        2,
        "the second retry must wait out the 2s backoff"
    );

    cx.background_executor
        .advance_clock(Duration::from_millis(3));
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        3,
        "the failed save must arrive on the third attempt"
    );
    let saved = persister
        .saved_snapshot()
        .expect("the third save must succeed");
    assert!(saved.entries.contains_key("retry_key"));
}

#[gpui::test]
fn persist_prune_is_retried_after_failed_save(cx: &mut TestAppContext) {
    let persister = RecordingPersister::default();
    let (_handle, _entity) = setup_driver(cx, persister.clone(), "pruned_key");

    set_value(cx, "pruned_key", "v1");
    cx.run_until_parked();
    assert_eq!(persister.attempts(), 1);
    assert!(
        persister
            .saved_snapshot()
            .expect("first save succeeded")
            .entries
            .contains_key("pruned_key")
    );

    persister.fail_next(1);
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.remove_queries(&QueryKeyFilter::Exact(&QueryKey::from("pruned_key")));
        });
    });
    bump_cache_mutation(cx);
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        2,
        "the prune flush must attempt a save"
    );

    cx.background_executor
        .advance_clock(Duration::from_millis(1_001));
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        3,
        "the failed prune save must be retried"
    );
    let saved = persister
        .saved_snapshot()
        .expect("the retried prune save must succeed");
    assert!(
        !saved.entries.contains_key("pruned_key"),
        "the retried save must no longer contain the pruned key: {:?}",
        saved.entries.keys().collect::<Vec<_>>()
    );
}

#[gpui::test]
fn persist_bump_during_failing_save_retries_without_backoff(cx: &mut TestAppContext) {
    let gate = SaveGate::default();
    let persister = RecordingPersister {
        gate: Some(Arc::new(gate.clone())),
        ..RecordingPersister::default()
    };
    persister.fail_next(1);
    let (_handle, _entity) = setup_driver(cx, persister.clone(), "retry_key");

    set_value(cx, "retry_key", "v1");
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        1,
        "the first save must be blocked in flight"
    );

    bump_cache_mutation(cx);
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        1,
        "a bump during the save must not start a second save"
    );

    gate.release();
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        2,
        "a bump during the failing save must retry without advancing the clock"
    );
    let saved = persister
        .saved_snapshot()
        .expect("the immediate retry must succeed");
    assert_eq!(
        saved.entries.get("retry_key").map(|e| &e.value),
        Some(&serde_json::json!("v1"))
    );
}

#[gpui::test]
fn persist_bump_during_backoff_retries_now(cx: &mut TestAppContext) {
    let persister = RecordingPersister::default();
    persister.fail_next(1);
    let (_handle, _entity) = setup_driver(cx, persister.clone(), "retry_key");

    set_value(cx, "retry_key", "v1");
    cx.run_until_parked();
    assert_eq!(persister.attempts(), 1, "the first save must have failed");

    bump_cache_mutation(cx);
    cx.run_until_parked();
    assert_eq!(
        persister.attempts(),
        2,
        "a bump during the backoff wait must retry without advancing the clock"
    );
    let saved = persister
        .saved_snapshot()
        .expect("the immediate retry must succeed");
    assert_eq!(
        saved.entries.get("retry_key").map(|e| &e.value),
        Some(&serde_json::json!("v1"))
    );
}

#[gpui::test]
fn persist_always_failing_saves_are_bounded_by_backoff(cx: &mut TestAppContext) {
    let persister = RecordingPersister::default();
    persister.set_always_fail(true);
    let (_handle, _entity) = setup_driver(cx, persister.clone(), "retry_key");

    set_value(cx, "retry_key", "v1");
    cx.run_until_parked();
    assert_eq!(persister.attempts(), 1);

    for _ in 0..600 {
        cx.background_executor.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }

    let attempts = persister.attempts();
    assert!(
        (10..=20).contains(&attempts),
        "ten simulated minutes of failures must stay bounded by the backoff schedule, got {attempts} saves"
    );
}

#[derive(Clone, Default)]
struct AddressPersister(Arc<StdMutex<Vec<usize>>>);

impl Persister for AddressPersister {
    async fn load(&self) -> Result<PersistSnapshot, PersistError> {
        Ok(PersistSnapshot::new())
    }

    async fn save(&self, snapshot: &PersistSnapshot) -> Result<(), PersistError> {
        self.0
            .lock()
            .unwrap()
            .push(std::ptr::from_ref(snapshot).addr());
        Ok(())
    }
}

#[gpui::test]
fn persist_flushes_update_one_store_without_copying_it(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let persister = AddressPersister::default();
    let (_handle, _entity) = cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.register_serializer::<String, QueryError>(ser_string);
            let handle = client.persist_with(persister.clone(), zero_debounce(), cx);
            let entity = client.resource::<String, QueryError>("one_store", cx);
            entity.update(cx, |r, _| {
                r.apply_success("v0".to_string(), crate::client::current_time_ms())
            });
            (handle, entity)
        })
    });
    for value in ["v1", "v2", "v3"] {
        set_value(cx, "one_store", value);
        cx.run_until_parked();
    }

    let addresses = persister.0.lock().unwrap().clone();
    assert_eq!(addresses.len(), 3);
    assert!(addresses.iter().all(|address| *address == addresses[0]));
}

fn remove_key(cx: &mut TestAppContext, key: &str) {
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.remove_queries(&QueryKeyFilter::Exact(&QueryKey::from(key)));
        });
    });
}

fn hold_success<T: Clone + Send + Sync + 'static>(
    cx: &mut TestAppContext,
    key: &str,
    value: T,
) -> Entity<QueryResource<T, QueryError>> {
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            let entity = client.resource::<T, QueryError>(QueryKey::from(key), cx);
            entity.update(cx, |r, _| {
                r.apply_success(value, crate::client::current_time_ms())
            });
            entity
        })
    })
}

fn saved_paths(persister: &RecordingPersister) -> Vec<String> {
    let saved = persister.saved_snapshot().expect("a save succeeded");
    let mut paths: Vec<String> = saved.entries.into_keys().collect();
    paths.sort();
    paths
}

#[gpui::test]
fn swapped_key_is_pruned_and_survives_a_failed_save(cx: &mut TestAppContext) {
    let persister = RecordingPersister::default();
    let (_handle, _kept) = setup_driver(cx, persister.clone(), "kept");
    let _old = hold_success(cx, "old", "v".to_string());
    bump_cache_mutation(cx);
    cx.run_until_parked();
    assert_eq!(saved_paths(&persister), ["kept", "old"]);

    persister.fail_next(1);
    remove_key(cx, "old");
    let _new = hold_success(cx, "new", "v".to_string());
    bump_cache_mutation(cx);
    cx.run_until_parked();
    assert_eq!(persister.attempts(), 2);
    assert_eq!(saved_paths(&persister), ["kept", "old"]);

    cx.background_executor
        .advance_clock(Duration::from_millis(1_001));
    cx.run_until_parked();
    assert_eq!(persister.attempts(), 3);
    assert_eq!(saved_paths(&persister), ["kept", "new"]);
}

#[gpui::test]
fn removed_key_is_pruned_while_two_types_share_another_key(cx: &mut TestAppContext) {
    let persister = RecordingPersister::default();
    let (_handle, _text) = setup_driver(cx, persister.clone(), "shared");
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.register_serializer::<u64, QueryError>(|n| serde_json::json!(n));
        });
    });
    let _number = hold_success(cx, "shared", 7_u64);
    let _gone = hold_success(cx, "gone", "v".to_string());
    bump_cache_mutation(cx);
    cx.run_until_parked();
    assert_eq!(saved_paths(&persister), ["gone", "shared"]);

    remove_key(cx, "gone");
    bump_cache_mutation(cx);
    cx.run_until_parked();
    assert_eq!(saved_paths(&persister), ["shared"]);
}

#[gpui::test]
fn failed_save_of_two_types_under_one_key_forgets_both(cx: &mut TestAppContext) {
    let persister = RecordingPersister::default();
    let (_handle, _kept) = setup_driver(cx, persister.clone(), "kept");
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.register_serializer::<u64, QueryError>(|n| serde_json::json!(n));
        });
    });
    bump_cache_mutation(cx);
    cx.run_until_parked();

    for (key, keep_text) in [("first", true), ("second", false)] {
        let attempts = persister.attempts();
        persister.fail_next(1);
        let text = hold_success(cx, key, "v".to_string());
        let number = hold_success(cx, key, 7_u64);
        bump_cache_mutation(cx);
        cx.run_until_parked();
        assert_eq!(persister.attempts(), attempts + 1);

        let survivor = if keep_text {
            number.update(cx, |r, _| r.reset());
            serde_json::json!("v")
        } else {
            text.update(cx, |r, _| r.reset());
            serde_json::json!(7)
        };
        cx.background_executor
            .advance_clock(Duration::from_millis(1_001));
        cx.run_until_parked();
        let saved = persister.saved_snapshot().expect("the retry succeeded");
        assert_eq!(saved.entries.get(key).map(|e| &e.value), Some(&survivor));
    }
}
