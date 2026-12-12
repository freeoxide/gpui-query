use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{AppContext as _, BorrowAppContext as _, Entity, TestAppContext};

use crate::client::QueryClient;
use crate::core::{
    CachePolicy, InfiniteQueryResource, MutationResource, MutationStatus, QueryError, QueryKey,
    QueryKeyFilter, QueryResource, QueryStatus, RequestPolicy, RetryPolicy,
};
use crate::hook::*;
use crate::tests::test_support::*;

#[gpui::test]
fn test_stored_mutation_task_aborted_when_entity_dropped(cx: &mut TestAppContext) {
    setup_test(cx);

    let landed = Arc::new(Mutex::new(0u32));
    let landed_clone = landed.clone();

    let gate = Gate::new();
    let gate_clone = gate.clone();
    let executor = cx.background_executor.clone();

    {
        #[allow(dead_code)]
        struct H {
            _mutation: Entity<MutationResource<String, String, QueryError>>,
        }

        let harness = cx.new(|cx| {
            let (entity, _sub) = use_mutation::<String, String, QueryError, _>((), cx);

            mutate(
                &entity,
                "vars".to_string(),
                move |_v| {
                    let landed_clone = landed_clone.clone();
                    let gate_clone = gate_clone.clone();
                    let executor = executor.clone();
                    async move {
                        gate_clone.wait(&executor).await;
                        *landed_clone.lock().unwrap() += 1;
                        Ok::<_, QueryError>("done".to_string())
                    }
                },
                cx,
            );
            assert!(
                entity.read(cx).is_loading(),
                "mutation should be Loading while the gated fetcher is parked"
            );
            H { _mutation: entity }
        });

        cx.update(|cx| {
            assert!(
                harness.read(cx)._mutation.read(cx).is_loading(),
                "mutation still Loading before entity drop"
            );
        });

        drop(harness);
    }

    cx.update(|_| {});

    gate.release();
    cx.run_until_parked();

    assert_eq!(
        *landed.lock().unwrap(),
        0,
        "superseded/dropped mutation task must be aborted — its post-gate side \
         effect should never land"
    );
}

#[gpui::test]
fn test_mutate_from_two_spawn_contexts_second_rejected(cx: &mut TestAppContext) {
    setup_test(cx);

    let first_call_count = Arc::new(Mutex::new(0u32));
    let second_call_count = Arc::new(Mutex::new(0u32));

    let gate = Gate::new();
    let gate_for_first = gate.clone();
    let executor = cx.background_executor.clone();

    #[allow(dead_code)]
    struct H {
        mutation: Entity<MutationResource<String, String, QueryError>>,
    }
    let fc = first_call_count.clone();
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_mutation::<String, String, QueryError, _>((), cx);
        let executor = executor.clone();
        mutate(
            &entity,
            "first".to_string(),
            move |_v| {
                let fc = fc.clone();
                let gate_for_first = gate_for_first.clone();
                let executor = executor.clone();
                async move {
                    *fc.lock().unwrap() += 1;
                    gate_for_first.wait(&executor).await;
                    Ok::<_, QueryError>("first-result".to_string())
                }
            },
            cx,
        );
        H { mutation: entity }
    });

    cx.update(|cx| {
        assert!(
            harness.read(cx).mutation.read(cx).is_loading(),
            "first mutate should be Loading while parked on the gate"
        );
    });

    let sc = second_call_count.clone();
    let second_ran = Gate::new();
    let second_ran_clone = second_ran.clone();
    let _second_task = harness.update(cx, |_this, cx| {
        cx.spawn(async move |weak_self, async_cx| {
            if let Some(h) = weak_self.upgrade() {
                let _ = h.update(async_cx, |this, cx| {
                    let sc = sc.clone();
                    mutate(
                        &this.mutation,
                        "second".to_string(),
                        move |_v| {
                            let sc = sc.clone();
                            async move {
                                *sc.lock().unwrap() += 1;
                                Ok::<_, QueryError>("second-result".to_string())
                            }
                        },
                        cx,
                    );
                });
            }
            second_ran_clone.release();
        })
    });

    cx.run_until_parked();
    assert!(
        second_ran.is_released(),
        "second mutate's spawn context must execute so the TOCTOU guard is \
         actually exercised"
    );

    assert_eq!(
        *second_call_count.lock().unwrap(),
        0,
        "second mutate from a different spawn context must be rejected while \
         the first is Loading"
    );
    assert_eq!(
        *first_call_count.lock().unwrap(),
        1,
        "first mutate's fetcher should run exactly once"
    );
    cx.update(|cx| {
        assert!(
            harness.read(cx).mutation.read(cx).is_loading(),
            "first mutate must still be Loading — the rejected second mutate \
             must not have corrupted the in-flight first"
        );
    });

    gate.release();
    cx.run_until_parked();
}

#[gpui::test]
fn hook_query_discarded_success_keeps_active_retry_count(cx: &mut TestAppContext) {
    setup_test(cx);

    let gate_a = Gate::new();
    let gate_a_for_fetch = gate_a.clone();
    let gate_b = Gate::new();
    let gate_b_for_fetch = gate_b.clone();
    let b_calls = Arc::new(Mutex::new(0u32));
    let b_calls_for_fetch = b_calls.clone();
    let executor = cx.background_executor.clone();

    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query_manual::<&'static str, QueryError, _>(
            QueryKey::from("discarded-success-retry-count"),
            CachePolicy::NoCache,
            RequestPolicy::LatestWins,
            cx,
        );
        entity.update(cx, |r, _| {
            r.set_retry_policy(RetryPolicy::new(3).with_delay(0))
        });

        let executor_for_a = executor.clone();
        fetch_query(
            &entity,
            move || {
                let gate_a_for_fetch = gate_a_for_fetch.clone();
                let executor_for_a = executor_for_a.clone();
                async move {
                    gate_a_for_fetch.wait(&executor_for_a).await;
                    Ok::<_, QueryError>("superseded-data")
                }
            },
            cx,
        );

        let executor_for_b = executor.clone();
        fetch_query(
            &entity,
            move || {
                let b_calls_for_fetch = b_calls_for_fetch.clone();
                let gate_b_for_fetch = gate_b_for_fetch.clone();
                let executor_for_b = executor_for_b.clone();
                async move {
                    let n = {
                        let mut g = b_calls_for_fetch.lock().unwrap();
                        *g += 1;
                        *g
                    };
                    if n >= 2 {
                        gate_b_for_fetch.wait(&executor_for_b).await;
                    }
                    Err::<_, QueryError>(QueryError::response("b-fail"))
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    gate_a.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(5));
    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            harness.read(cx).entity.read(cx).retry_count(),
            1,
            "a discarded superseded success must not clobber the active \
             request's mid-flight retry count"
        );
    });

    gate_b.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(20));
    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).entity.read(cx);
        assert_eq!(crate::core::QueryStatus::Failure, resource.status());
        assert!(
            resource.data().is_none(),
            "the superseded success must never land"
        );
        assert_eq!(resource.retry_count(), 0);
    });
}

#[gpui::test]
fn hook_infinite_retry_count_tracks_attempts(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let calls = Arc::new(Mutex::new(0u32));
    let calls_for_fetch = calls.clone();
    let gate = Gate::new();
    let gate_for_fetch = gate.clone();
    let executor = cx.background_executor.clone();

    struct H {
        entity: Entity<InfiniteQueryResource<Vec<i32>, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_infinite_query(
            InfiniteQueryOptions::new("infinite-retry-count")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 0 })
                .retry_policy(RetryPolicy::new(5).with_delay(0)),
            move |_last_page| {
                let calls_for_fetch = calls_for_fetch.clone();
                let gate_for_fetch = gate_for_fetch.clone();
                let executor = executor.clone();
                async move {
                    let n = {
                        let mut g = calls_for_fetch.lock().unwrap();
                        *g += 1;
                        *g
                    };
                    if n >= 2 {
                        gate_for_fetch.wait(&executor).await;
                    }
                    Err::<_, QueryError>(QueryError::response("inf-transient"))
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            harness.read(cx).entity.read(cx).retry_count(),
            1,
            "infinite retry attempts must be reflected in retry_count while \
             the retry sequence is in flight"
        );
    });

    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(20));
    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            crate::core::QueryStatus::Failure,
            harness.read(cx).entity.read(cx).status()
        );
    });
}

#[gpui::test]
fn hook_mutation_retry_count_reset_on_success(cx: &mut TestAppContext) {
    setup_test(cx);

    let calls = Arc::new(Mutex::new(0u32));
    let calls_for_mutator = calls.clone();

    struct H {
        mutation: Entity<MutationResource<String, String, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_mutation::<String, String, QueryError, _>(
            MutationOptions {
                retry_policy: RetryPolicy::new(2).with_delay(0),
                gc_time_ms: 300_000,
            },
            cx,
        );
        mutate(
            &entity,
            "vars".to_string(),
            move |_v| {
                let calls_for_mutator = calls_for_mutator.clone();
                async move {
                    let n = {
                        let mut g = calls_for_mutator.lock().unwrap();
                        *g += 1;
                        *g
                    };
                    if n < 3 {
                        Err::<String, _>(QueryError::response("transient"))
                    } else {
                        Ok::<_, QueryError>("recovered".to_string())
                    }
                }
            },
            cx,
        );
        H { mutation: entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).mutation.read(cx);
        assert_eq!(resource.status(), MutationStatus::Success);
        assert_eq!(
            resource.retry_count(),
            0,
            "an accepted success must reset the retry counter, matching the \
             query family"
        );
    });
}

#[gpui::test]
fn optimistic_set_query_data_reaches_mounted_use_query_observer(cx: &mut TestAppContext) {
    setup_test(cx);

    struct H {
        _entity: Entity<QueryResource<String, QueryError>>,
        _sub: gpui::Subscription,
    }

    let key = QueryKey::from("optimistic-notify");
    let harness = cx.new(|cx| {
        let (entity, sub) = use_query_manual::<String, QueryError, _>(
            key.clone(),
            CachePolicy::NoCache,
            RequestPolicy::LatestWins,
            cx,
        );
        H {
            _entity: entity,
            _sub: sub,
        }
    });

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _notified = harness.update(cx, |_, cx| {
        cx.observe_self(move |_, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });

    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>(key.clone(), "v1".to_string(), cx);
        });
    });
    cx.run_until_parked();

    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>(key, "v2".to_string(), cx);
        });
    });
    cx.run_until_parked();

    assert_eq!(
        hits.load(Ordering::SeqCst),
        2,
        "both optimistic writes must re-render the mounted consumer; the second \
         is a same-status write that only the data epoch lets through"
    );
}

#[gpui::test]
fn prefetch_completion_reaches_mounted_use_query_observer(cx: &mut TestAppContext) {
    setup_test(cx);

    struct H {
        entity: Entity<QueryResource<String, QueryError>>,
        _sub: gpui::Subscription,
    }

    let key = QueryKey::from("prefetch-notify");
    let prepared = cx
        .update(|cx| {
            cx.update_global::<QueryClient, _>(|client, cx| {
                client.prepare_fetch_query::<String, QueryError>(key.clone(), cx)
            })
        })
        .expect("prepare_fetch_query should start");

    let harness = cx.new(|cx| {
        let (entity, sub) = use_query_manual::<String, QueryError, _>(
            key.clone(),
            CachePolicy::NoCache,
            RequestPolicy::LatestWins,
            cx,
        );
        assert_eq!(entity.entity_id(), prepared.entity.entity_id());
        H { entity, _sub: sub }
    });

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _notified = harness.update(cx, |_, cx| {
        cx.observe_self(move |_, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });

    cx.update(|cx| {
        prepared.complete_success("v1".to_string(), cx);
    });
    cx.run_until_parked();

    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>(key, "v2".to_string(), cx);
        });
    });
    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            harness.read(cx).entity.read(cx).data(),
            Some(&"v2".to_string())
        );
    });
    assert_eq!(
        hits.load(Ordering::SeqCst),
        2,
        "prefetch completion and the same-status optimistic write must both \
         re-render the mounted consumer"
    );
}

#[gpui::test]
fn manual_append_page_reaches_mounted_use_infinite_query_observer(cx: &mut TestAppContext) {
    setup_test(cx);

    struct H {
        entity: Entity<InfiniteQueryResource<Vec<u32>, QueryError>>,
        _sub: gpui::Subscription,
    }

    let harness = cx.new(|cx| {
        let (entity, sub) = use_infinite_query(
            InfiniteQueryOptions::new("infinite-append-notify"),
            |_last: Option<&Vec<u32>>| async move { Ok::<_, QueryError>((vec![1], false)) },
            cx,
        );
        H { entity, _sub: sub }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            harness.read(cx).entity.read(cx).status(),
            crate::core::QueryStatus::Success
        );
    });

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _notified = harness.update(cx, |_, cx| {
        cx.observe_self(move |_, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });

    harness.update(cx, |h, cx| {
        h.entity.update(cx, |r, cx| {
            r.append_page(vec![2]);
            cx.notify();
        });
    });
    cx.run_until_parked();

    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "a same-status manual page write must re-render the mounted infinite consumer"
    );
}

#[gpui::test]
fn test_reset_queries_wakes_mounted_observer(cx: &mut TestAppContext) {
    setup_test(cx);

    struct H {
        entity: Entity<QueryResource<String, QueryError>>,
        _sub: gpui::Subscription,
    }

    let key = QueryKey::from("reset-queries-notify");
    let harness = cx.new(|cx| {
        let (entity, sub) = use_query_manual::<String, QueryError, _>(
            key.clone(),
            CachePolicy::NoCache,
            RequestPolicy::LatestWins,
            cx,
        );
        H { entity, _sub: sub }
    });

    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>(key.clone(), "v1".to_string(), cx);
        });
    });
    cx.run_until_parked();

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _notified = harness.update(cx, |_, cx| {
        cx.observe_self(move |_, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });

    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.reset_queries(&QueryKeyFilter::Exact(&key), cx);
        });
    });
    cx.run_until_parked();

    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "reset_queries must wake the mounted consumer: it clears data and \
         drops status to Idle, so the observer dedup passes"
    );
    cx.update(|cx| {
        let resource = harness.read(cx).entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Idle);
        assert!(resource.data().is_none(), "reset must clear the data");
    });
}

#[gpui::test]
fn test_observer_stays_silent_on_retry_count_only_change(cx: &mut TestAppContext) {
    setup_test(cx);

    struct H {
        entity: Entity<QueryResource<String, QueryError>>,
        _sub: gpui::Subscription,
    }

    let key = QueryKey::from("observer-retry-silence");
    let harness = cx.new(|cx| {
        let (entity, sub) = use_query_manual::<String, QueryError, _>(
            key.clone(),
            CachePolicy::NoCache,
            RequestPolicy::LatestWins,
            cx,
        );
        H { entity, _sub: sub }
    });

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _notified = harness.update(cx, |_, cx| {
        cx.observe_self(move |_, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });

    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>(key.clone(), "v1".to_string(), cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "precondition: the seeded data change woke the consumer once"
    );

    harness.update(cx, |h, cx| {
        h.entity.update(cx, |r, cx| {
            r.increment_retry();
            cx.notify();
        });
    });
    cx.run_until_parked();

    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "a retry-count-only change bumps neither status nor data epoch, so \
         the observer dedup must suppress the wake"
    );

    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.set_query_data::<String, QueryError>(key, "v2".to_string(), cx);
        });
    });
    cx.run_until_parked();

    assert_eq!(
        hits.load(Ordering::SeqCst),
        2,
        "a data-epoch change must still wake the mounted consumer"
    );
}

#[gpui::test]
fn c1_cancel_late_completion_ignored_after_cancel_queries(cx: &mut TestAppContext) {
    setup_test(cx);
    let gate = Gate::new();
    let gate_for_fetch = gate.clone();
    let executor = cx.background_executor.clone();
    let calls = Arc::new(Mutex::new(0u32));
    let calls_for_fetch = calls.clone();
    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
        _sub: gpui::Subscription,
    }
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("c1-cancel-late")
                .cache_policy(CachePolicy::NoCache)
                .retry_policy(RetryPolicy::no_retries()),
            move |_signal| {
                let calls_for_fetch = calls_for_fetch.clone();
                let gate_for_fetch = gate_for_fetch.clone();
                let executor = executor.clone();
                async move {
                    *calls_for_fetch.lock().unwrap() += 1;
                    gate_for_fetch.wait(&executor).await;
                    Ok::<_, QueryError>("late-data")
                }
            },
            cx,
        );
        H { entity, _sub }
    });
    cx.run_until_parked();
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.cancel_queries(
                &QueryKeyFilter::Exact(&QueryKey::from("c1-cancel-late")),
                cx,
            );
        });
    });
    let (status_after, active_after, ignored_after, cancelled_after) = cx.update(|cx| {
        let r = harness.read(cx).entity.read(cx);
        (
            r.status(),
            r.active_request_id(),
            r.ignored_results(),
            r.cancelled_count(),
        )
    });
    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(20));
    cx.run_until_parked();
    let (final_status, final_data, final_ignored) = cx.update(|cx| {
        let r = harness.read(cx).entity.read(cx);
        (r.status(), r.data().copied(), r.ignored_results())
    });
    assert_eq!(status_after, QueryStatus::Cancelled);
    assert_eq!(active_after, None);
    assert_eq!(ignored_after, 0);
    assert_eq!(cancelled_after, 1);
    assert_eq!(final_status, QueryStatus::Cancelled);
    assert_eq!(final_data, None);
    assert_eq!(final_ignored, 1);
    assert_eq!(*calls.lock().unwrap(), 1);
}

#[gpui::test]
fn c1_cancel_signal_honouring_fetcher_does_not_retry_after_cancel_queries(cx: &mut TestAppContext) {
    setup_test(cx);
    let gate = Gate::new();
    let gate_for_fetch = gate.clone();
    let executor = cx.background_executor.clone();
    let calls = Arc::new(Mutex::new(0u32));
    let calls_for_fetch = calls.clone();
    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
        _sub: gpui::Subscription,
    }
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("c1-cancel-retry")
                .cache_policy(CachePolicy::NoCache)
                .retry_policy(RetryPolicy::new(3).with_delay(5_000)),
            move |signal| {
                let calls_for_fetch = calls_for_fetch.clone();
                let gate_for_fetch = gate_for_fetch.clone();
                let executor = executor.clone();
                async move {
                    *calls_for_fetch.lock().unwrap() += 1;
                    gate_for_fetch.wait(&executor).await;
                    if signal.is_cancelled() {
                        Err::<_, QueryError>(QueryError::cancelled("cancelled"))
                    } else {
                        Ok::<_, QueryError>("unexpected")
                    }
                }
            },
            cx,
        );
        H { entity, _sub }
    });
    cx.run_until_parked();
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.cancel_queries(
                &QueryKeyFilter::Exact(&QueryKey::from("c1-cancel-retry")),
                cx,
            );
        });
    });
    gate.release();
    for _ in 0..4 {
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(6_000));
        cx.run_until_parked();
    }
    assert_eq!(*calls.lock().unwrap(), 1);
    cx.update(|cx| {
        let r = harness.read(cx).entity.read(cx);
        assert_eq!(r.status(), QueryStatus::Cancelled);
        assert_eq!(r.active_request_id(), None);
        assert!(!r.is_loading());
        assert_eq!(r.retry_count(), 0);
    });
}

#[gpui::test]
fn c1_dropped_entity_does_not_retry_after_backoff(cx: &mut TestAppContext) {
    setup_test(cx);
    let calls = Arc::new(Mutex::new(0u32));
    let calls_for_fetch = calls.clone();
    #[allow(dead_code)]
    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
        _sub: gpui::Subscription,
    }
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("c1-drop-retry")
                .cache_policy(CachePolicy::NoCache)
                .retry_policy(RetryPolicy::new(3).with_delay(5_000)),
            move |_signal| {
                let calls_for_fetch = calls_for_fetch.clone();
                async move {
                    *calls_for_fetch.lock().unwrap() += 1;
                    Err::<&'static str, QueryError>(QueryError::response("always fails"))
                }
            },
            cx,
        );
        H { entity, _sub }
    });
    cx.run_until_parked();
    let calls_before_drop = *calls.lock().unwrap();
    drop(harness);
    cx.update(|_| {});
    cx.run_until_parked();
    for _ in 0..4 {
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(6_000));
        cx.run_until_parked();
    }
    assert_eq!(calls_before_drop, 1);
    assert_eq!(*calls.lock().unwrap(), 1);
}

#[gpui::test]
fn c1_cancel_infinite_err_restores_success_and_keeps_pages_after_cancel_queries(
    cx: &mut TestAppContext,
) {
    setup_query_client(cx);
    let gate = Gate::new();
    let gate_for_fetch = gate.clone();
    let executor = cx.background_executor.clone();
    let calls = Arc::new(Mutex::new(0u32));
    let calls_for_fetch = calls.clone();
    struct H {
        entity: Entity<InfiniteQueryResource<Vec<i32>, QueryError>>,
        _sub: gpui::Subscription,
    }
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_infinite_query(
            InfiniteQueryOptions::new("c1-cancel-infinite-retry")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 0 })
                .retry_policy(RetryPolicy::new(3).with_delay(5_000)),
            |_last_page| async move { Ok::<_, QueryError>((vec![1], true)) },
            cx,
        );
        H { entity, _sub }
    });
    cx.run_until_parked();
    harness.update(cx, |this, cx| {
        let calls_for_fetch = calls_for_fetch.clone();
        let gate_for_fetch = gate_for_fetch.clone();
        let executor = executor.clone();
        fetch_next_page_infinite(
            &this.entity,
            move |_last_page| {
                let calls_for_fetch = calls_for_fetch.clone();
                let gate_for_fetch = gate_for_fetch.clone();
                let executor = executor.clone();
                async move {
                    *calls_for_fetch.lock().unwrap() += 1;
                    gate_for_fetch.wait(&executor).await;
                    Err::<_, QueryError>(QueryError::response("page failed"))
                }
            },
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.cancel_queries(
                &QueryKeyFilter::Exact(&QueryKey::from("c1-cancel-infinite-retry")),
                cx,
            );
        });
    });
    gate.release();
    for _ in 0..4 {
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(6_000));
        cx.run_until_parked();
    }
    assert_eq!(*calls.lock().unwrap(), 1);
    cx.update(|cx| {
        let r = harness.read(cx).entity.read(cx);
        assert_eq!(r.status(), QueryStatus::Success);
        assert_eq!(r.active_request_id(), None);
        assert!(!r.is_fetching_next_page());
        assert_eq!(r.retry_count(), 0);
        assert_eq!(r.page_count(), 1);
        assert_eq!(r.first_page(), Some(&vec![1]));
        assert!(r.is_page_data_valid());
    });
}

#[gpui::test]
fn c1_cancel_infinite_fetch_unwedges_ignore_while_loading(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let gate = Gate::new();
    let gate_for_fetch = gate.clone();
    let executor = cx.background_executor.clone();
    let late_calls = Arc::new(Mutex::new(0u32));
    let late_calls_for_fetch = late_calls.clone();
    let second_calls = Arc::new(Mutex::new(0u32));
    let second_calls_for_fetch = second_calls.clone();
    struct H {
        entity: Entity<InfiniteQueryResource<Vec<i32>, QueryError>>,
        _sub: gpui::Subscription,
    }
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_infinite_query(
            InfiniteQueryOptions::new("c1-cancel-infinite")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 0 })
                .request_policy(RequestPolicy::IgnoreWhileLoading)
                .retry_policy(RetryPolicy::no_retries()),
            |_last_page| async move { Ok::<_, QueryError>((vec![1], true)) },
            cx,
        );
        H { entity, _sub }
    });
    cx.run_until_parked();
    harness.update(cx, |this, cx| {
        let late_calls_for_fetch = late_calls_for_fetch.clone();
        let gate_for_fetch = gate_for_fetch.clone();
        let executor = executor.clone();
        fetch_next_page_infinite(
            &this.entity,
            move |_last_page| {
                let late_calls_for_fetch = late_calls_for_fetch.clone();
                let gate_for_fetch = gate_for_fetch.clone();
                let executor = executor.clone();
                async move {
                    *late_calls_for_fetch.lock().unwrap() += 1;
                    gate_for_fetch.wait(&executor).await;
                    Ok::<_, QueryError>((vec![99], true))
                }
            },
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.cancel_queries(
                &QueryKeyFilter::Exact(&QueryKey::from("c1-cancel-infinite")),
                cx,
            );
        });
    });
    let (loading_after, active_after, fetching_after, pages_after, status_after) =
        cx.update(|cx| {
            let r = harness.read(cx).entity.read(cx);
            (
                r.is_loading(),
                r.active_request_id(),
                r.is_fetching_next_page(),
                r.pages().iter().map(|p| (**p).clone()).collect::<Vec<_>>(),
                r.status(),
            )
        });
    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(20));
    cx.run_until_parked();
    let (late_pages, late_status, late_ignored) = cx.update(|cx| {
        let r = harness.read(cx).entity.read(cx);
        (
            r.pages().iter().map(|p| (**p).clone()).collect::<Vec<_>>(),
            r.status(),
            r.ignored_results(),
        )
    });
    harness.update(cx, |this, cx| {
        let second_calls_for_fetch = second_calls_for_fetch.clone();
        fetch_next_page_infinite(
            &this.entity,
            move |_last_page| {
                let second_calls_for_fetch = second_calls_for_fetch.clone();
                async move {
                    *second_calls_for_fetch.lock().unwrap() += 1;
                    Ok::<_, QueryError>((vec![2], false))
                }
            },
            cx,
        );
    });
    cx.run_until_parked();
    let final_pages = cx.update(|cx| {
        harness
            .read(cx)
            .entity
            .read(cx)
            .pages()
            .iter()
            .map(|p| (**p).clone())
            .collect::<Vec<_>>()
    });
    assert!(!loading_after);
    assert_eq!(active_after, None);
    assert!(!fetching_after);
    assert_eq!(pages_after, vec![vec![1]]);
    assert_eq!(status_after, QueryStatus::Success);
    assert_eq!(late_pages, vec![vec![1]]);
    assert_eq!(late_status, QueryStatus::Success);
    assert_eq!(late_ignored, 1);
    assert_eq!(*late_calls.lock().unwrap(), 1);
    assert_eq!(*second_calls.lock().unwrap(), 1);
    assert_eq!(final_pages, vec![vec![1], vec![2]]);
}

#[gpui::test]
fn c1_loading_notify_fetch_query_wakes_observer(cx: &mut TestAppContext) {
    setup_test(cx);
    let gate = Gate::new();
    let gate_for_fetch = gate.clone();
    let executor = cx.background_executor.clone();
    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
        _sub: gpui::Subscription,
    }
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query_manual::<&'static str, QueryError, _>(
            QueryKey::from("c1-notify-fetch"),
            CachePolicy::NoCache,
            RequestPolicy::LatestWins,
            cx,
        );
        H { entity, _sub }
    });
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _notified = harness.update(cx, |_, cx| {
        cx.observe_self(move |_, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });
    cx.run_until_parked();
    hits.store(0, Ordering::SeqCst);
    harness.update(cx, |this, cx| {
        let gate_for_fetch = gate_for_fetch.clone();
        let executor = executor.clone();
        fetch_query(
            &this.entity,
            move || {
                let gate_for_fetch = gate_for_fetch.clone();
                let executor = executor.clone();
                async move {
                    gate_for_fetch.wait(&executor).await;
                    Ok::<_, QueryError>("data")
                }
            },
            cx,
        );
    });
    cx.run_until_parked();
    let hits_after_start = hits.load(Ordering::SeqCst);
    let status_after_start = cx.update(|cx| harness.read(cx).entity.read(cx).status());
    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(20));
    cx.run_until_parked();
    assert_eq!(status_after_start, QueryStatus::LoadingEmpty);
    assert!(
        hits_after_start >= 1,
        "fetch_query starting a load must wake the observer"
    );
    cx.update(|cx| {
        assert_eq!(harness.read(cx).entity.read(cx).data(), Some(&"data"));
    });
}

#[gpui::test]
fn c1_loading_notify_fetch_next_page_wakes_observer(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let gate = Gate::new();
    let gate_for_fetch = gate.clone();
    let executor = cx.background_executor.clone();
    struct H {
        entity: Entity<InfiniteQueryResource<Vec<i32>, QueryError>>,
        _sub: gpui::Subscription,
    }
    let harness = cx.new(|cx| {
        let entity = cx.update_global::<QueryClient, _>(|client, cx| {
            client.infinite_resource_with_policies::<Vec<i32>, QueryError>(
                QueryKey::from("c1-notify-infinite"),
                CachePolicy::Ttl { ttl_ms: 0 },
                RequestPolicy::LatestWins,
                cx,
            )
        });
        let observer = crate::client::InfiniteQueryObserver::new(&entity);
        let sub = observer.observe(cx).expect("observer subscription");
        H { entity, _sub: sub }
    });
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _notified = harness.update(cx, |_, cx| {
        cx.observe_self(move |_, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });
    cx.run_until_parked();
    hits.store(0, Ordering::SeqCst);
    harness.update(cx, |this, cx| {
        let gate_for_fetch = gate_for_fetch.clone();
        let executor = executor.clone();
        fetch_next_page_infinite(
            &this.entity,
            move |_last_page| {
                let gate_for_fetch = gate_for_fetch.clone();
                let executor = executor.clone();
                async move {
                    gate_for_fetch.wait(&executor).await;
                    Ok::<_, QueryError>((vec![1], false))
                }
            },
            cx,
        );
    });
    cx.run_until_parked();
    let hits_after_start = hits.load(Ordering::SeqCst);
    let (status_after_start, fetching_after_start) = cx.update(|cx| {
        let r = harness.read(cx).entity.read(cx);
        (r.status(), r.is_fetching_next_page())
    });
    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(20));
    cx.run_until_parked();
    assert_eq!(status_after_start, QueryStatus::LoadingEmpty);
    assert!(fetching_after_start);
    assert!(
        hits_after_start >= 1,
        "fetch_next_page_infinite starting a load must wake the observer"
    );
    cx.update(|cx| {
        let r = harness.read(cx).entity.read(cx);
        assert_eq!(r.status(), QueryStatus::Success);
        assert_eq!(r.page_count(), 1);
    });
}

#[gpui::test]
fn c1_loading_notify_prepare_fetch_query_wakes_observer(cx: &mut TestAppContext) {
    setup_test(cx);
    struct H {
        entity: Entity<QueryResource<String, QueryError>>,
        _sub: gpui::Subscription,
    }
    let key = QueryKey::from("c1-notify-prepare");
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query_manual::<String, QueryError, _>(
            key.clone(),
            CachePolicy::NoCache,
            RequestPolicy::LatestWins,
            cx,
        );
        H { entity, _sub }
    });
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _notified = harness.update(cx, |_, cx| {
        cx.observe_self(move |_, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });
    cx.run_until_parked();
    hits.store(0, Ordering::SeqCst);
    let prepared = cx
        .update(|cx| {
            cx.update_global::<QueryClient, _>(|client, cx| {
                client.prepare_fetch_query::<String, QueryError>(key.clone(), cx)
            })
        })
        .expect("prepare_fetch_query should start");
    cx.run_until_parked();
    let hits_after_start = hits.load(Ordering::SeqCst);
    let status_after_start = cx.update(|cx| harness.read(cx).entity.read(cx).status());
    cx.update(|cx| prepared.complete_success("data".to_string(), cx));
    cx.run_until_parked();
    assert_eq!(status_after_start, QueryStatus::LoadingEmpty);
    assert!(
        hits_after_start >= 1,
        "prepare_fetch_query starting a load must wake the observer"
    );
    cx.update(|cx| {
        assert_eq!(
            harness.read(cx).entity.read(cx).data(),
            Some(&"data".to_string())
        );
    });
}
