//! Retry-aware page-fetch runner with two-phase completion.

use std::sync::Arc;

use crate::core::{InfiniteQueryResource, QuerySignal, RequestId};

use crate::hook::{current_time_ms, read_entity};

/// The runner is direction-agnostic; this carries the cursor page and the
/// `is_next` flag passed to
/// [`InfiniteQueryResource::complete_success_with_guard`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PageDirection {
    Next,
    Previous,
}

impl PageDirection {
    fn is_next(self) -> bool {
        matches!(self, PageDirection::Next)
    }

    /// Last page for `Next`, first for `Previous`; the `Arc<T>` accessor is a refcount bump, no page clone.
    fn cursor_page_arc<T: Clone + Send + Sync + 'static, E>(
        self,
        resource: &InfiniteQueryResource<T, E>,
    ) -> Option<Arc<T>> {
        match self {
            PageDirection::Next => resource.last_page_arc(),
            PageDirection::Previous => resource.first_page_arc(),
        }
    }
}

pub(super) struct PageFetch<'a, T, E> {
    pub(super) entity: &'a gpui::WeakEntity<InfiniteQueryResource<T, E>>,
    pub(super) request_id: RequestId,
    pub(super) retry_policy: &'a crate::core::RetryPolicy,
    pub(super) direction: PageDirection,
}

/// Two-phase completion so a superseded request never writes; a cancelled
/// or superseded fetch stops retrying after the delay. The cursor is read
/// once; manual `append_page`/`prepend_page` between retries isn't covered.
pub(super) async fn run_fetch_page_with_id<T, E, F, Fut>(
    run: PageFetch<'_, T, E>,
    fetcher: &F,
    cx: &mut gpui::AsyncApp,
) where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    F: Fn(Option<&T>) -> Fut + 'static,
    Fut: std::future::Future<Output = Result<(T, bool), E>> + Send + 'static,
{
    let cursor_page_arc: Option<Arc<T>> = {
        let Some(e) = run.entity.upgrade() else {
            return;
        };
        read_entity(&e, cx, |r, _| run.direction.cursor_page_arc(r)).flatten()
    };

    let mut attempt: u32 = 0;

    loop {
        let result = fetcher(cursor_page_arc.as_deref()).await;

        let now_ms = current_time_ms();

        match result {
            Ok((page, has_more)) => {
                run.succeed(page, has_more, now_ms, cx);
                return;
            }
            Err(error) => {
                if run.live_resource(cx).is_none() {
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

                let Some(e) = run.live_resource(cx) else {
                    return;
                };
                e.update(cx, |resource, _cx| {
                    resource.increment_retry();
                });
            }
        }
    }
}

impl<T, E> PageFetch<'_, T, E>
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    fn live_resource(
        &self,
        cx: &gpui::AsyncApp,
    ) -> Option<gpui::Entity<InfiniteQueryResource<T, E>>> {
        let e = self.entity.upgrade()?;
        let (cancelled, still_current) = read_entity(&e, cx, |r, _| {
            (
                r.signal().is_some_and(QuerySignal::is_cancelled),
                r.is_current_request(self.request_id),
            )
        })
        .unwrap_or((true, false));
        (!cancelled && still_current).then_some(e)
    }

    fn succeed(&self, page: T, has_more: bool, now_ms: u64, cx: &mut gpui::AsyncApp) {
        let Some(e) = self.entity.upgrade() else {
            return;
        };
        e.update(cx, |resource, cx| {
            if let Some(guard) = resource.accept_current_request(self.request_id) {
                resource.reset_retry_count();
                resource.complete_success_with_guard(
                    guard,
                    page,
                    has_more,
                    self.direction.is_next(),
                    now_ms,
                );
                cx.notify();
                #[cfg(feature = "persist")]
                cx.default_global::<crate::client::CacheMutation>();
            }
        });
    }

    fn fail(&self, error: E, cx: &mut gpui::AsyncApp) {
        let Some(e) = self.entity.upgrade() else {
            return;
        };
        e.update(cx, |resource, cx| {
            if let Some(guard) = resource.accept_current_request(self.request_id) {
                resource.reset_retry_count();
                resource.complete_failure_with_guard(guard, error);
                cx.notify();
                #[cfg(feature = "persist")]
                cx.default_global::<crate::client::CacheMutation>();
            }
        });
    }
}
