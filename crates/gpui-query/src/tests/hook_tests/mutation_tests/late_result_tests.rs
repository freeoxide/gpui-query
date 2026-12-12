use std::sync::{Arc, Mutex};

use gpui::{AppContext as _, Entity, TestAppContext};

use crate::core::{MutationResource, MutationStatus, QueryError, RetryPolicy};
use crate::hook::*;
use crate::tests::test_support::*;

#[gpui::test]
fn test_mutate_late_err_after_reset_keeps_idle(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let error_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let settled_calls = Arc::new(Mutex::new(Vec::<(Option<String>, Option<String>)>::new()));
    let ec = error_calls.clone();
    let sc = settled_calls.clone();

    let gate = Gate::new();
    let gate_for_mutator = gate.clone();
    let executor = cx.background_executor.clone();

    struct H {
        mutation: Entity<MutationResource<String, String, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) =
            use_mutation::<String, String, QueryError, _>(no_retry_mutation_options(), cx);
        let gate_for_mutator = gate_for_mutator.clone();
        let executor = executor.clone();
        mutate_with_callbacks(
            &entity,
            "reset-late-err".to_string(),
            move |_| {
                let gate_for_mutator = gate_for_mutator.clone();
                let executor = executor.clone();
                async move {
                    gate_for_mutator.wait(&executor).await;
                    Err::<String, _>(QueryError::response("late-failure"))
                }
            },
            MutationCallbacks::<String, QueryError>::new()
                .on_error(move |err: &QueryError| {
                    ec.lock().unwrap().push(err.to_string());
                })
                .on_settled(
                    move |opt_data: Option<&String>, opt_err: Option<&QueryError>| {
                        sc.lock().unwrap().push((
                            opt_data.map(|d| d.to_string()),
                            opt_err.map(|e| e.to_string()),
                        ));
                    },
                ),
            cx,
        );
        H { mutation: entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert!(
            harness.read(cx).mutation.read(cx).is_loading(),
            "precondition: mutation Loading while parked on the gate"
        );
    });

    harness.update(cx, |h, cx| {
        h.mutation.update(cx, |m, _| {
            m.reset();
        });
    });

    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(5));
    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).mutation.read(cx);
        assert_eq!(
            resource.status(),
            MutationStatus::Idle,
            "a late Err must not overwrite reset Idle"
        );
        assert!(
            resource.error().is_none(),
            "a late Err must not install an error after reset"
        );
    });
    assert!(
        error_calls.lock().unwrap().is_empty(),
        "on_error must not fire with the transient error after reset"
    );
    assert_eq!(
        settled_calls.lock().unwrap().as_slice(),
        [(None, None)],
        "on_settled receives no data and no error after reset"
    );
}

#[gpui::test]
fn test_mutate_late_err_after_cancel_keeps_cancel_error(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let error_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let settled_calls = Arc::new(Mutex::new(Vec::<(Option<String>, Option<String>)>::new()));
    let ec = error_calls.clone();
    let sc = settled_calls.clone();

    let gate = Gate::new();
    let gate_for_mutator = gate.clone();
    let executor = cx.background_executor.clone();

    struct H {
        mutation: Entity<MutationResource<String, String, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) =
            use_mutation::<String, String, QueryError, _>(no_retry_mutation_options(), cx);
        let gate_for_mutator = gate_for_mutator.clone();
        let executor = executor.clone();
        mutate_with_callbacks(
            &entity,
            "cancel-late-err".to_string(),
            move |_| {
                let gate_for_mutator = gate_for_mutator.clone();
                let executor = executor.clone();
                async move {
                    gate_for_mutator.wait(&executor).await;
                    Err::<String, _>(QueryError::response("late-failure"))
                }
            },
            MutationCallbacks::<String, QueryError>::new()
                .on_error(move |err: &QueryError| {
                    ec.lock().unwrap().push(err.to_string());
                })
                .on_settled(
                    move |opt_data: Option<&String>, opt_err: Option<&QueryError>| {
                        sc.lock().unwrap().push((
                            opt_data.map(|d| d.to_string()),
                            opt_err.map(|e| e.to_string()),
                        ));
                    },
                ),
            cx,
        );
        H { mutation: entity }
    });

    cx.run_until_parked();

    harness.update(cx, |h, cx| {
        h.mutation.update(cx, |m, _| {
            m.cancel(QueryError::cancelled("user aborted"));
        });
    });

    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(5));
    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).mutation.read(cx);
        assert_eq!(
            resource.status(),
            MutationStatus::Failure,
            "a late Err must not overwrite the cancelled Failure status"
        );
        assert!(
            resource
                .error()
                .map(|e| e.to_string())
                .is_some_and(|e| e.contains("user aborted")),
            "the cancel error must survive the late Err"
        );
    });
    let errors = error_calls.lock().unwrap();
    assert_eq!(errors.len(), 1, "on_error fires once for the cancelled run");
    assert!(
        errors[0].contains("user aborted"),
        "on_error receives the cancel error, not the transient error"
    );
    let settled = settled_calls.lock().unwrap();
    assert_eq!(
        settled.len(),
        1,
        "on_settled fires once for the cancelled run"
    );
    assert!(settled[0].0.is_none(), "on_settled receives no data");
    assert!(
        settled[0]
            .1
            .as_ref()
            .is_some_and(|e| e.contains("user aborted")),
        "on_settled receives the cancel error"
    );
}

#[gpui::test]
fn test_mutate_late_err_from_superseded_run_does_not_touch_new_run(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let call_count = Arc::new(Mutex::new(0u32));
    let error_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let settled_calls = Arc::new(Mutex::new(Vec::<(Option<String>, Option<String>)>::new()));
    let cc = call_count.clone();
    let ec = error_calls.clone();
    let sc = settled_calls.clone();

    let gate = Gate::new();
    let gate_for_mutator = gate.clone();
    let executor = cx.background_executor.clone();

    struct H {
        mutation: Entity<MutationResource<String, String, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let options = MutationOptions {
            retry_policy: RetryPolicy::new(2).with_delay(0),
            gc_time_ms: 300_000,
        };
        let (entity, _sub) = use_mutation::<String, String, QueryError, _>(options, cx);
        let gate_for_mutator = gate_for_mutator.clone();
        let executor = executor.clone();
        let cc = cc.clone();
        mutate_with_callbacks(
            &entity,
            "run-a".to_string(),
            move |_| {
                let gate_for_mutator = gate_for_mutator.clone();
                let executor = executor.clone();
                let cc = cc.clone();
                async move {
                    *cc.lock().unwrap() += 1;
                    gate_for_mutator.wait(&executor).await;
                    Err::<String, _>(QueryError::response("run-a-failure"))
                }
            },
            MutationCallbacks::<String, QueryError>::new()
                .on_error(move |err: &QueryError| {
                    ec.lock().unwrap().push(err.to_string());
                })
                .on_settled(
                    move |opt_data: Option<&String>, opt_err: Option<&QueryError>| {
                        sc.lock().unwrap().push((
                            opt_data.map(|d| d.to_string()),
                            opt_err.map(|e| e.to_string()),
                        ));
                    },
                ),
            cx,
        );
        H { mutation: entity }
    });

    cx.run_until_parked();
    assert_eq!(
        *call_count.lock().unwrap(),
        1,
        "precondition: run A mutator started before cancel and begin"
    );

    harness.update(cx, |h, cx| {
        h.mutation.update(cx, |m, _| {
            m.cancel(QueryError::cancelled("user aborted"));
            m.begin("run-b".to_string());
        });
    });

    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(5));
    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).mutation.read(cx);
        assert!(
            resource.is_loading(),
            "run B must still be Loading after run A settles late"
        );
        assert_eq!(
            resource.variables(),
            Some(&"run-b".to_string()),
            "run B variables must survive run A settling late"
        );
        assert_eq!(
            resource.retry_count(),
            0,
            "run A must not increment run B retry_count"
        );
        assert!(
            resource.error().is_none(),
            "run B must have no error from run A"
        );
    });
    assert_eq!(
        *call_count.lock().unwrap(),
        1,
        "run A must not retry into run B"
    );
    assert!(
        error_calls.lock().unwrap().is_empty(),
        "no callback carries run A transient error as run B outcome"
    );
    assert_eq!(
        settled_calls.lock().unwrap().as_slice(),
        [(None, None)],
        "run A settles with no data and no error against run B"
    );
}

#[gpui::test]
fn test_mutate_retryable_late_err_after_cancel_skips_backoff(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let call_count = Arc::new(Mutex::new(0u32));
    let error_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let settled_calls = Arc::new(Mutex::new(Vec::<(Option<String>, Option<String>)>::new()));
    let cc = call_count.clone();
    let ec = error_calls.clone();
    let sc = settled_calls.clone();

    let gate = Gate::new();
    let gate_for_mutator = gate.clone();
    let executor = cx.background_executor.clone();

    struct H {
        mutation: Entity<MutationResource<String, String, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let options = MutationOptions {
            retry_policy: RetryPolicy::new(3).with_delay(30_000),
            gc_time_ms: 300_000,
        };
        let (entity, _sub) = use_mutation::<String, String, QueryError, _>(options, cx);
        let gate_for_mutator = gate_for_mutator.clone();
        let executor = executor.clone();
        let cc = cc.clone();
        mutate_with_callbacks(
            &entity,
            "cancel-retryable".to_string(),
            move |_| {
                let gate_for_mutator = gate_for_mutator.clone();
                let executor = executor.clone();
                let cc = cc.clone();
                async move {
                    *cc.lock().unwrap() += 1;
                    gate_for_mutator.wait(&executor).await;
                    Err::<String, _>(QueryError::response("transient-failure"))
                }
            },
            MutationCallbacks::<String, QueryError>::new()
                .on_error(move |err: &QueryError| {
                    ec.lock().unwrap().push(err.to_string());
                })
                .on_settled(
                    move |opt_data: Option<&String>, opt_err: Option<&QueryError>| {
                        sc.lock().unwrap().push((
                            opt_data.map(|d| d.to_string()),
                            opt_err.map(|e| e.to_string()),
                        ));
                    },
                ),
            cx,
        );
        H { mutation: entity }
    });

    cx.run_until_parked();

    harness.update(cx, |h, cx| {
        h.mutation.update(cx, |m, _| {
            m.cancel(QueryError::cancelled("user aborted"));
        });
    });

    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(5));
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(1));
    cx.run_until_parked();

    assert_eq!(
        *call_count.lock().unwrap(),
        1,
        "a cancelled mutation must not invoke the mutator again"
    );
    cx.update(|cx| {
        let resource = harness.read(cx).mutation.read(cx);
        assert_eq!(
            resource.retry_count(),
            0,
            "a cancelled mutation must not increment retry_count before backing off"
        );
        assert!(
            resource
                .error()
                .map(|e| e.to_string())
                .is_some_and(|e| e.contains("user aborted")),
            "the cancel error must survive the retryable late Err"
        );
    });
    let errors = error_calls.lock().unwrap();
    assert_eq!(
        errors.len(),
        1,
        "on_error fires without waiting out the backoff"
    );
    assert!(
        errors[0].contains("user aborted"),
        "on_error receives the cancel error, not the transient error"
    );
    assert_eq!(
        settled_calls.lock().unwrap().len(),
        1,
        "on_settled fires without waiting out the backoff"
    );
}

#[gpui::test]
fn test_mutate_unstarted_run_late_err_after_cancel_and_rebegin_keeps_new_run(
    cx: &mut TestAppContext,
) {
    setup_query_client(cx);

    let call_count = Arc::new(Mutex::new(0u32));
    let error_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let settled_calls = Arc::new(Mutex::new(Vec::<(Option<String>, Option<String>)>::new()));
    let cc = call_count.clone();
    let ec = error_calls.clone();
    let sc = settled_calls.clone();

    let gate = Gate::new();
    let gate_for_mutator = gate.clone();
    let executor = cx.background_executor.clone();

    struct H {
        mutation: Entity<MutationResource<String, String, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let options = MutationOptions {
            retry_policy: RetryPolicy::new(2).with_delay(0),
            gc_time_ms: 300_000,
        };
        let (entity, _sub) = use_mutation::<String, String, QueryError, _>(options, cx);
        let gate_for_mutator = gate_for_mutator.clone();
        let executor = executor.clone();
        let cc = cc.clone();
        mutate_with_callbacks(
            &entity,
            "run-a".to_string(),
            move |_| {
                let gate_for_mutator = gate_for_mutator.clone();
                let executor = executor.clone();
                let cc = cc.clone();
                async move {
                    *cc.lock().unwrap() += 1;
                    gate_for_mutator.wait(&executor).await;
                    Err::<String, _>(QueryError::response("run-a-failure"))
                }
            },
            MutationCallbacks::<String, QueryError>::new()
                .on_error(move |err: &QueryError| {
                    ec.lock().unwrap().push(err.to_string());
                })
                .on_settled(
                    move |opt_data: Option<&String>, opt_err: Option<&QueryError>| {
                        sc.lock().unwrap().push((
                            opt_data.map(|d| d.to_string()),
                            opt_err.map(|e| e.to_string()),
                        ));
                    },
                ),
            cx,
        );
        H { mutation: entity }
    });

    harness.update(cx, |h, cx| {
        h.mutation.update(cx, |m, _| {
            m.cancel(QueryError::cancelled("user aborted"));
            m.begin("run-b".to_string());
        });
    });

    gate.release();
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(5));
    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).mutation.read(cx);
        assert!(
            resource.is_loading(),
            "run B must still be Loading after unstarted run A settles late"
        );
        assert_eq!(
            resource.variables(),
            Some(&"run-b".to_string()),
            "run B variables must survive unstarted run A settling late"
        );
        assert_eq!(
            resource.retry_count(),
            0,
            "unstarted run A must not increment run B retry_count"
        );
        assert!(
            resource.error().is_none(),
            "run B must have no error from run A"
        );
    });
    assert_eq!(
        *call_count.lock().unwrap(),
        1,
        "unstarted run A must not retry into run B"
    );
    assert!(
        error_calls.lock().unwrap().is_empty(),
        "no callback reports run A transient error as run B outcome"
    );
    assert_eq!(
        settled_calls.lock().unwrap().as_slice(),
        [(None, None)],
        "run A settles with no data and no error against run B"
    );
}

#[gpui::test]
fn test_mutation_loop_drops_entity_during_backoff_and_stops(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let call_count = Arc::new(Mutex::new(0u32));
    let error_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let settled_calls = Arc::new(Mutex::new(Vec::<(Option<String>, Option<String>)>::new()));
    let cc = call_count.clone();
    let ec = error_calls.clone();
    let sc = settled_calls.clone();

    struct H;

    let view = cx.new(|_| H);
    let (entity, sub) = view.update(cx, |_, cx| {
        let options = MutationOptions {
            retry_policy: RetryPolicy::new(3).with_delay(1_000),
            gc_time_ms: 300_000,
        };
        let (entity, sub) = use_mutation::<String, String, QueryError, _>(options, cx);
        mutate_with_callbacks(
            &entity,
            "drop-during-backoff".to_string(),
            move |_| {
                let cc = cc.clone();
                async move {
                    *cc.lock().unwrap() += 1;
                    Err::<String, _>(QueryError::response("transient-failure"))
                }
            },
            MutationCallbacks::<String, QueryError>::new()
                .on_error(move |err: &QueryError| {
                    ec.lock().unwrap().push(err.to_string());
                })
                .on_settled(
                    move |opt_data: Option<&String>, opt_err: Option<&QueryError>| {
                        sc.lock().unwrap().push((
                            opt_data.map(|d| d.to_string()),
                            opt_err.map(|e| e.to_string()),
                        ));
                    },
                ),
            cx,
        );
        (entity, sub)
    });

    cx.run_until_parked();

    assert_eq!(
        *call_count.lock().unwrap(),
        1,
        "precondition: first attempt ran and parked in backoff"
    );
    cx.update(|cx| {
        assert_eq!(
            entity.read(cx).retry_count(),
            1,
            "precondition: retry was incremented before the backoff timer"
        );
    });

    drop(entity);
    drop(sub);
    drop(view);
    cx.update(|_| {});
    cx.run_until_parked();

    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(10));
    cx.run_until_parked();

    assert_eq!(
        *call_count.lock().unwrap(),
        1,
        "a mutation dropped during backoff must not invoke the mutator again"
    );
    assert_eq!(
        error_calls.lock().unwrap().clone(),
        Vec::<String>::new(),
        "no callback fires after the mutation is dropped during backoff"
    );
    assert!(
        settled_calls.lock().unwrap().is_empty(),
        "no settled callback fires after the mutation is dropped during backoff"
    );
}
