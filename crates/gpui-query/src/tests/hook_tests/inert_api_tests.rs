use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{AppContext as _, Entity, TestAppContext};

use crate::core::{
    CachePolicy, InfiniteQueryResource, MutationResource, MutationStatus, QueryError,
    QueryResource, QueryStatus, RefetchTrigger, RetryPolicy,
};
use crate::hook::*;
use crate::tests::test_support::*;

#[gpui::test]
fn test_refetch_on_mount_never_skips_idle_fetch(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let fetch_count = Arc::new(Mutex::new(0u32));
    let fc = fetch_count.clone();

    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let mut opts =
            QueryOptions::new("never-on-mount").cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 });
        opts.refetch_on_mount = RefetchTrigger::Never;
        let (entity, _sub) = use_query(
            opts,
            move |_signal| {
                let fc = fc.clone();
                async move {
                    *fc.lock().unwrap() += 1;
                    Ok::<_, QueryError>("never-data")
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            harness.read(cx).entity.read(cx).status(),
            QueryStatus::Idle,
            "Never must leave a fresh entity Idle on mount"
        );
    });
    assert_eq!(
        *fetch_count.lock().unwrap(),
        0,
        "Never must not run the fetcher on mount"
    );
}

#[gpui::test]
fn test_refetch_on_mount_never_with_force_fetches(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let fetch_count = Arc::new(Mutex::new(0u32));
    let fc = fetch_count.clone();

    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let mut opts = QueryOptions::new("never-force-on-mount")
            .cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 })
            .force();
        opts.refetch_on_mount = RefetchTrigger::Never;
        let (entity, _sub) = use_query(
            opts,
            move |_signal| {
                let fc = fc.clone();
                async move {
                    *fc.lock().unwrap() += 1;
                    Ok::<_, QueryError>("forced-data")
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Success);
        assert_eq!(resource.data(), Some(&"forced-data"));
    });
    assert_eq!(
        *fetch_count.lock().unwrap(),
        1,
        "force must override Never and run the fetcher once"
    );
}

#[gpui::test]
fn test_refetch_on_mount_if_stale_skips_fresh_success(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let fetch_count = Arc::new(Mutex::new(0u32));
    let fc = fetch_count.clone();

    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let mut opts =
            QueryOptions::new("if-stale-fresh").cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 });
        opts.refetch_on_mount = RefetchTrigger::IfStale;
        let (entity, _sub) = use_query(
            opts,
            move |_signal| {
                let fc = fc.clone();
                async move {
                    *fc.lock().unwrap() += 1;
                    Ok::<_, QueryError>("first-data")
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();
    assert_eq!(*fetch_count.lock().unwrap(), 1);

    let fc2 = fetch_count.clone();
    let harness2 = cx.new(|cx| {
        let mut opts =
            QueryOptions::new("if-stale-fresh").cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 });
        opts.refetch_on_mount = RefetchTrigger::IfStale;
        let (entity, _sub) = use_query(
            opts,
            move |_signal| {
                let fc2 = fc2.clone();
                async move {
                    *fc2.lock().unwrap() += 1;
                    Ok::<_, QueryError>("second-data")
                }
            },
            cx,
        );
        assert_eq!(
            entity.entity_id(),
            harness.read(cx).entity.entity_id(),
            "remount must reuse the cached entity"
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            harness2.read(cx).entity.read(cx).data(),
            Some(&"first-data"),
            "IfStale must keep fresh Success data on remount"
        );
    });
    assert_eq!(
        *fetch_count.lock().unwrap(),
        1,
        "IfStale must not refetch a fresh Success entry"
    );
}

#[gpui::test]
fn test_refetch_on_mount_if_stale_refetches_expired_success(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let fetch_count = Arc::new(Mutex::new(0u32));
    let fc = fetch_count.clone();

    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let mut opts =
            QueryOptions::new("if-stale-expired").cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 });
        opts.refetch_on_mount = RefetchTrigger::IfStale;
        let (entity, _sub) = use_query(
            opts,
            move |_signal| {
                let fc = fc.clone();
                async move {
                    *fc.lock().unwrap() += 1;
                    Ok::<_, QueryError>("first-data")
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    let entity = cx.update(|cx| harness.read(cx).entity.clone());
    cx.update(|cx| {
        entity.update(cx, |resource, _cx| resource.invalidate());
    });

    let fc2 = fetch_count.clone();
    let harness2 = cx.new(|cx| {
        let mut opts =
            QueryOptions::new("if-stale-expired").cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 });
        opts.refetch_on_mount = RefetchTrigger::IfStale;
        let (entity, _sub) = use_query(
            opts,
            move |_signal| {
                let fc2 = fc2.clone();
                async move {
                    *fc2.lock().unwrap() += 1;
                    Ok::<_, QueryError>("second-data")
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness2.read(cx).entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Success);
        assert_eq!(resource.data(), Some(&"second-data"));
    });
    assert_eq!(
        *fetch_count.lock().unwrap(),
        2,
        "IfStale must refetch an expired Success entry on remount"
    );
}

#[gpui::test]
fn test_refetch_on_mount_if_stale_refetches_failure(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let fetch_count = Arc::new(Mutex::new(0u32));
    let fc = fetch_count.clone();

    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let mut opts = QueryOptions::new("if-stale-failed")
            .cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 })
            .retry_policy(RetryPolicy::no_retries());
        opts.refetch_on_mount = RefetchTrigger::IfStale;
        let (entity, _sub) = use_query(
            opts,
            move |_signal| {
                let fc = fc.clone();
                async move {
                    *fc.lock().unwrap() += 1;
                    Err::<&'static str, _>(QueryError::response("first failed"))
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            harness.read(cx).entity.read(cx).status(),
            QueryStatus::Failure,
            "precondition: first fetch must have failed"
        );
    });
    assert_eq!(*fetch_count.lock().unwrap(), 1);

    let fc2 = fetch_count.clone();
    let harness2 = cx.new(|cx| {
        let mut opts =
            QueryOptions::new("if-stale-failed").cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 });
        opts.refetch_on_mount = RefetchTrigger::IfStale;
        let (entity, _sub) = use_query(
            opts,
            move |_signal| {
                let fc2 = fc2.clone();
                async move {
                    *fc2.lock().unwrap() += 1;
                    Ok::<_, QueryError>("recovered-data")
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness2.read(cx).entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Success);
        assert_eq!(resource.data(), Some(&"recovered-data"));
    });
    assert_eq!(
        *fetch_count.lock().unwrap(),
        2,
        "IfStale must refetch a failed entity on remount"
    );
}

#[gpui::test]
fn c1_failure_with_data_refetches_on_remount(cx: &mut TestAppContext) {
    setup_query_client(cx);
    let fetch_count = Arc::new(Mutex::new(0u32));
    let fc = fetch_count.clone();
    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
        _sub: gpui::Subscription,
    }
    let make_fetcher = {
        let fc = fc.clone();
        move |_signal: crate::core::QuerySignal| {
            let fc = fc.clone();
            async move {
                let mut n = fc.lock().unwrap();
                *n += 1;
                if *n == 2 {
                    Err::<&'static str, _>(QueryError::response("refetch failed"))
                } else if *n == 1 {
                    Ok::<_, QueryError>("first-data")
                } else {
                    Ok::<_, QueryError>("recovered-data")
                }
            }
        }
    };
    let fetcher_first = make_fetcher.clone();
    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("c1-failure-remount")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 })
                .retry_policy(RetryPolicy::no_retries()),
            fetcher_first,
            cx,
        );
        H { entity, _sub }
    });
    cx.run_until_parked();
    let fetcher_second = make_fetcher.clone();
    let harness2 = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("c1-failure-remount")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 })
                .retry_policy(RetryPolicy::no_retries())
                .force(),
            fetcher_second,
            cx,
        );
        H { entity, _sub }
    });
    cx.run_until_parked();
    let (status_after_failure, data_after_failure) = cx.update(|cx| {
        let r = harness2.read(cx).entity.read(cx);
        (r.status(), r.data().copied())
    });
    let fetcher_third = make_fetcher.clone();
    let harness3 = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("c1-failure-remount")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 })
                .retry_policy(RetryPolicy::no_retries()),
            fetcher_third,
            cx,
        );
        H { entity, _sub }
    });
    cx.run_until_parked();
    assert_eq!(status_after_failure, QueryStatus::Failure);
    assert_eq!(data_after_failure, Some("first-data"));
    cx.update(|cx| {
        let r = harness3.read(cx).entity.read(cx);
        assert_eq!(r.status(), QueryStatus::Success);
        assert_eq!(r.data(), Some(&"recovered-data"));
    });
    assert_eq!(*fetch_count.lock().unwrap(), 3);
    let _ = harness;
}

#[gpui::test]
fn test_use_infinite_query_unbounded_remount_clears_max_pages(cx: &mut TestAppContext) {
    setup_query_client(cx);

    struct H {
        entity: Entity<InfiniteQueryResource<Vec<i32>, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_infinite_query(
            InfiniteQueryOptions::new("infinite-unbounded-remount")
                .max_pages(2)
                .cache_policy(CachePolicy::Ttl { ttl_ms: 0 }),
            |_last_page| async move { Ok::<_, QueryError>((vec![1], true)) },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            harness.read(cx).entity.read(cx).max_pages(),
            Some(2),
            "precondition: first mount bounds pages at 2"
        );
    });

    let harness2 = cx.new(|cx| {
        let (entity, _sub) = use_infinite_query(
            InfiniteQueryOptions::new("infinite-unbounded-remount")
                .unbounded_pages()
                .cache_policy(CachePolicy::Ttl { ttl_ms: 0 }),
            |_last_page| async move { Ok::<_, QueryError>((vec![2], true)) },
            cx,
        );
        assert_eq!(
            entity.entity_id(),
            harness.read(cx).entity.entity_id(),
            "remount must reuse the same infinite entity"
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness2.read(cx).entity.read(cx);
        assert_eq!(
            resource.max_pages(),
            None,
            "unbounded_pages on remount must clear the previous limit"
        );
        assert_eq!(resource.pages().len(), 1);
    });
}

#[gpui::test]
fn test_use_infinite_query_unchanged_remount_does_not_notify_entity(cx: &mut TestAppContext) {
    setup_query_client(cx);

    struct H {
        entity: Entity<InfiniteQueryResource<Vec<i32>, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_infinite_query(
            InfiniteQueryOptions::new("infinite-unchanged-remount")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 0 }),
            |_last_page| async move { Ok::<_, QueryError>((vec![1], true)) },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_observer = hits.clone();
    let _entity_subscription = harness.update(cx, |h, cx| {
        cx.observe(&h.entity, move |_, _, _| {
            hits_for_observer.fetch_add(1, Ordering::SeqCst);
        })
    });
    hits.store(0, Ordering::SeqCst);

    let remounted = harness.update(cx, |_h, cx| {
        let (entity, _sub) = use_infinite_query(
            InfiniteQueryOptions::new("infinite-unchanged-remount")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 0 }),
            |_last_page| async move { Ok::<_, QueryError>((vec![2], true)) },
            cx,
        );
        entity
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            remounted.entity_id(),
            harness.read(cx).entity.entity_id(),
            "remount must reuse the same infinite entity"
        );
    });
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "an unchanged infinite remount must not notify the entity"
    );
}

#[gpui::test]
fn test_use_query_without_query_client_falls_back_without_panic(cx: &mut TestAppContext) {
    struct H {
        entity: Entity<QueryResource<i32, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("no-client-fallback").cache_policy(CachePolicy::Ttl { ttl_ms: 0 }),
            |_signal| async move { Ok::<_, QueryError>(7) },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Success);
        assert_eq!(resource.data(), Some(&7));
    });
}
#[gpui::test]
fn test_use_query_unsignalled_opts_retries_according_to_retry_policy(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let fetch_count = Arc::new(Mutex::new(0u32));
    let fc = fetch_count.clone();

    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let opts = QueryOptions::new("unsignalled-opts-retry")
            .cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 })
            .retry_policy(RetryPolicy::new(1).with_delay(0));
        let (entity, _sub) = use_query_unsignalled_opts(
            opts,
            move || {
                let fc = fc.clone();
                async move {
                    let mut n = fc.lock().unwrap();
                    *n += 1;
                    if *n == 1 {
                        Err::<&'static str, _>(QueryError::response("first failed"))
                    } else {
                        Ok::<_, QueryError>("recovered-data")
                    }
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Success);
        assert_eq!(resource.data(), Some(&"recovered-data"));
    });
    assert_eq!(
        *fetch_count.lock().unwrap(),
        2,
        "unsignalled opts must retry once according to retry_policy"
    );
}

#[gpui::test]
fn test_force_on_fresh_success_remount_triggers_new_fetch(cx: &mut TestAppContext) {
    setup_query_client(cx);

    let fetch_count = Arc::new(Mutex::new(0u32));
    let fc = fetch_count.clone();

    struct H {
        entity: Entity<QueryResource<&'static str, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("force-fresh-remount")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 }),
            move |_signal| {
                let fc = fc.clone();
                async move {
                    *fc.lock().unwrap() += 1;
                    Ok::<_, QueryError>("first-data")
                }
            },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();
    assert_eq!(*fetch_count.lock().unwrap(), 1);

    let fc2 = fetch_count.clone();
    let harness2 = cx.new(|cx| {
        let (entity, _sub) = use_query(
            QueryOptions::new("force-fresh-remount")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 60_000 })
                .force(),
            move |_signal| {
                let fc2 = fc2.clone();
                async move {
                    *fc2.lock().unwrap() += 1;
                    Ok::<_, QueryError>("second-data")
                }
            },
            cx,
        );
        assert_eq!(
            entity.entity_id(),
            harness.read(cx).entity.entity_id(),
            "remount must reuse the cached entity"
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness2.read(cx).entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Success);
        assert_eq!(resource.data(), Some(&"second-data"));
    });
    assert_eq!(
        *fetch_count.lock().unwrap(),
        2,
        "force must refetch a fresh Success entry on remount"
    );
}

#[gpui::test]
fn test_use_infinite_query_without_query_client_falls_back_without_panic(cx: &mut TestAppContext) {
    struct H {
        entity: Entity<InfiniteQueryResource<Vec<i32>, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_infinite_query(
            InfiniteQueryOptions::new("infinite-no-client-fallback")
                .cache_policy(CachePolicy::Ttl { ttl_ms: 0 }),
            |_last_page| async move { Ok::<_, QueryError>((vec![1], true)) },
            cx,
        );
        H { entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).entity.read(cx);
        assert_eq!(resource.status(), QueryStatus::Success);
        assert_eq!(resource.pages().len(), 1);
    });
}

#[gpui::test]
fn test_use_mutation_without_query_client_falls_back_without_panic(cx: &mut TestAppContext) {
    struct H {
        mutation: Entity<MutationResource<String, String, QueryError>>,
    }

    let harness = cx.new(|cx| {
        let (entity, _sub) = use_mutation::<String, String, QueryError, _>((), cx);
        mutate(
            &entity,
            "vars".to_string(),
            move |_v| async move { Ok::<_, QueryError>("done".to_string()) },
            cx,
        );
        H { mutation: entity }
    });

    cx.run_until_parked();

    cx.update(|cx| {
        let resource = harness.read(cx).mutation.read(cx);
        assert_eq!(resource.status(), MutationStatus::Success);
        assert_eq!(resource.data(), Some(&"done".to_string()));
    });
}
