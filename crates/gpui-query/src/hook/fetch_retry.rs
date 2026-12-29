//! Request lifecycle helpers and retry-aware fetch functions for query resources.

use std::sync::Arc;

use gpui::{BorrowAppContext as _, Context, Entity};

use crate::client::QueryClient;
use crate::core::{
    CachePolicy, Fetched, QueryBeginResult, QueryFetchMode, QueryKey, QueryResource, QuerySignal,
    RequestId, RetryPolicy,
};

use super::{current_time_ms, read_entity};

pub(crate) struct FetchParts<T> {
    pub data: T,
    pub server_policy: Option<CachePolicy>,
    #[cfg(feature = "persist")]
    pub meta: Option<serde_json::Value>,
}

/// Plain `T` yields no server policy; [`Fetched<T>`] carries the optional
/// policy and (under `persist`) meta.
pub(crate) trait FetchedLike<T> {
    fn into_parts(self) -> FetchParts<T>;
}

impl<T> FetchedLike<T> for T {
    fn into_parts(self) -> FetchParts<T> {
        FetchParts {
            data: self,
            server_policy: None,
            #[cfg(feature = "persist")]
            meta: None,
        }
    }
}

impl<T> FetchedLike<T> for Fetched<T> {
    fn into_parts(self) -> FetchParts<T> {
        FetchParts {
            data: self.data,
            server_policy: self.cache_policy,
            #[cfg(feature = "persist")]
            meta: self.meta,
        }
    }
}

/// The fetch task owns this: the cache treats the request as running for as
/// long as `_running` lives.
pub(crate) struct StartedFetch {
    pub request_id: RequestId,
    pub signal: QuerySignal,
    _running: Arc<()>,
}

/// `None` means no fetch is needed. The bucket sequencer mints the
/// `RequestId`, shared with `prepare_fetch_query` (no collision).
pub(crate) fn begin_request_on_entity<T, E, C>(
    entity: &Entity<QueryResource<T, E>>,
    cx: &mut Context<C>,
    fetch_mode: QueryFetchMode,
    known_key: Option<QueryKey>,
) -> Option<StartedFetch>
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
    C: 'static,
{
    let now_ms = current_time_ms();

    let key = known_key.unwrap_or_else(|| entity.read_with(cx, |r, _| r.key().clone()));
    let maybe_request_id = if cx.has_global::<QueryClient>() {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.next_request_id_for_key::<T, E>(&key)
        })
    } else {
        None
    };

    let (request_id, signal) = entity.update(cx, |resource, cx| {
        let active_before = resource.active_request_id();
        match resource.begin_request_with_id(maybe_request_id, now_ms, fetch_mode) {
            // IgnoreWhileLoading hands back the still-active id unminted;
            // spawning here would race the original fetcher.
            QueryBeginResult::StaleCacheHit {
                request_id,
                replaced_request_id: None,
                ..
            } if Some(request_id) == active_before => None,
            QueryBeginResult::Started { request_id, .. }
            | QueryBeginResult::StaleCacheHit { request_id, .. } => {
                let signal = resource.signal().cloned().unwrap_or_default();
                cx.notify();
                Some((request_id, signal))
            }
            QueryBeginResult::CacheHit | QueryBeginResult::IgnoredWhileLoading { .. } => None,
        }
    })?;

    let running = if maybe_request_id.is_some() {
        cx.update_global::<QueryClient, _>(|client, _cx| {
            client.track_fetch::<T, E>(&key, request_id)
        })
    } else {
        Arc::default()
    };
    Some(StartedFetch {
        request_id,
        signal,
        _running: running,
    })
}

struct QueryRun<'a, T, E> {
    request_id: RequestId,
    retry_policy: &'a RetryPolicy,
    entity: &'a gpui::WeakEntity<QueryResource<T, E>>,
}

/// Shared retry loop; with `signal = Some`, a fresh signal is re-read after
/// each delay, and the loop stops once a newer request supersedes this one.
/// `cx.notify()` fires only on accepted results (observer dedupes retries).
async fn run_query_retry_loop<T, E, Out, F, Fut>(
    fetcher: F,
    run: QueryRun<'_, T, E>,
    cx: &mut gpui::AsyncApp,
    mut signal: Option<QuerySignal>,
) where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    Out: FetchedLike<T> + Send + 'static,
    F: Fn(Option<QuerySignal>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Out, E>> + Send + 'static,
{
    let mut attempt: u32 = 0;

    loop {
        let result = fetcher(signal.clone()).await;

        match result {
            Ok(out) => {
                run.succeed(out.into_parts(), cx);
                return;
            }
            Err(error) => {
                if !run.is_current(cx) {
                    return;
                }
                if !run.retry_policy.should_retry(attempt) {
                    run.fail(error, cx);
                    return;
                }
                let delay_ms = run.retry_policy.delay_for_attempt(attempt);
                attempt += 1;

                if delay_ms > 0 {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(delay_ms))
                        .await;
                }

                let Some(fresh_signal) = run.begin_retry(cx) else {
                    return;
                };
                if let Some(ref mut sig) = signal {
                    *sig = fresh_signal;
                }
            }
        }
    }
}

impl<T, E> QueryRun<'_, T, E>
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    fn succeed(&self, parts: FetchParts<T>, cx: &mut gpui::AsyncApp) {
        let now_ms = current_time_ms();
        let Some(e) = self.entity.upgrade() else {
            return;
        };
        e.update(cx, |resource, cx| {
            let Some(guard) = resource.accept_current_request(self.request_id) else {
                return;
            };
            resource.reset_retry_count();
            resource.complete_success(guard, parts.data, now_ms);
            if let Some(policy) = parts.server_policy {
                resource.set_cache_policy(policy);
            }
            cx.notify();
            #[cfg(feature = "persist")]
            cx.default_global::<crate::client::CacheMutation>();
            #[cfg(feature = "persist")]
            record_fetch_meta(resource, parts.meta, cx);
        });
    }

    fn is_current(&self, cx: &gpui::AsyncApp) -> bool {
        let Some(e) = self.entity.upgrade() else {
            return false;
        };
        read_entity(&e, cx, |r, _| r.is_current_request(self.request_id)).unwrap_or(false)
    }

    fn begin_retry(&self, cx: &mut gpui::AsyncApp) -> Option<QuerySignal> {
        let e = self.entity.upgrade()?;
        let (request_still_active, fresh_signal) = read_entity(&e, cx, |r, _| {
            (
                r.is_current_request(self.request_id),
                r.signal().cloned().unwrap_or_else(QuerySignal::new),
            )
        })
        .unwrap_or_else(|| (false, QuerySignal::new()));
        if !request_still_active {
            return None;
        }
        e.update(cx, |resource, _cx| {
            resource.increment_retry();
        });
        Some(fresh_signal)
    }

    fn fail(&self, error: E, cx: &mut gpui::AsyncApp) {
        let Some(e) = self.entity.upgrade() else {
            return;
        };
        let failure_now_ms = current_time_ms();
        e.update(cx, |resource, cx| {
            if let Some(guard) = resource.accept_current_request(self.request_id) {
                resource.reset_retry_count();
                resource.complete_failure(guard, error, failure_now_ms);
                cx.notify();
                #[cfg(feature = "persist")]
                cx.default_global::<crate::client::CacheMutation>();
            }
        });
    }
}

#[cfg(feature = "persist")]
fn record_fetch_meta<T, E>(
    resource: &QueryResource<T, E>,
    meta: Option<serde_json::Value>,
    cx: &mut gpui::App,
) where
    T: 'static,
    E: 'static,
{
    if let Some(meta) = meta
        && cx.has_global::<QueryClient>()
    {
        let key = resource.key().clone();
        cx.update_global::<QueryClient, _>(|client, _| {
            client.record_meta(key, meta);
        });
    }
}

/// No-signal wrapper over [`run_query_retry_loop`].
pub(crate) async fn fetch_with_retry<T, E, Out, F, Fut>(
    fetcher: F,
    fetch: &StartedFetch,
    retry_policy: &RetryPolicy,
    entity: &gpui::WeakEntity<QueryResource<T, E>>,
    cx: &mut gpui::AsyncApp,
) where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    Out: FetchedLike<T> + Send + 'static,
    F: Fn() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Out, E>> + Send + 'static,
{
    let wrapper = move |_: Option<QuerySignal>| fetcher();
    let run = QueryRun {
        request_id: fetch.request_id,
        retry_policy,
        entity,
    };
    run_query_retry_loop::<T, E, Out, _, _>(wrapper, run, cx, None).await;
}

/// Signal variant: each retry hands the fetcher a fresh signal from the resource.
pub(crate) async fn fetch_signal_with_retry<T, E, Out, F, Fut>(
    fetcher: F,
    fetch: &StartedFetch,
    retry_policy: &RetryPolicy,
    entity: &gpui::WeakEntity<QueryResource<T, E>>,
    cx: &mut gpui::AsyncApp,
) where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    Out: FetchedLike<T> + Send + 'static,
    F: Fn(QuerySignal) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Out, E>> + Send + 'static,
{
    let wrapper = move |sig: Option<QuerySignal>| fetcher(sig.unwrap_or_default());
    let run = QueryRun {
        request_id: fetch.request_id,
        retry_policy,
        entity,
    };
    run_query_retry_loop::<T, E, Out, _, _>(wrapper, run, cx, Some(fetch.signal.clone())).await;
}
