//! Event-handler entrypoints for fetching the next or previous page.

use gpui::{BorrowAppContext as _, Context, Entity};

use crate::client::QueryClient;
use crate::core::InfiniteQueryResource;

use super::fetch_runners::{PageDirection, PageFetch, run_fetch_page_with_id};
use crate::hook::current_time_ms;

/// If a fetch is already in flight, its signal is cancelled and the new request supersedes it.
///
/// # Example
///
/// ```no_run
/// use gpui_query::hook::fetch_next_page_infinite;
/// # #[derive(Clone)]
/// # struct Item;
/// # #[derive(Clone, Debug)]
/// # struct MyError;
/// # fn _doc(entity: &gpui::Entity<gpui_query::InfiniteQueryResource<Vec<Item>, MyError>>, cx: &mut gpui::Context<()>) {
///
/// fetch_next_page_infinite(entity, |last_page| async move {
///     Ok((vec![], false))
/// }, cx);
/// # }
/// ```
pub fn fetch_next_page_infinite<T, E, C, FNext, Fut>(
    entity: &Entity<InfiniteQueryResource<T, E>>,
    fetcher: FNext,
    cx: &mut Context<C>,
) where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    C: 'static,
    FNext: Fn(Option<&T>) -> Fut + 'static,
    Fut: std::future::Future<Output = Result<(T, bool), E>> + Send + 'static,
{
    spawn_page_fetch(entity, fetcher, PageDirection::Next, cx);
}

/// Backward variant: the fetcher receives the first page (not the last) as its cursor.
pub fn fetch_previous_page_infinite<T, E, C, FPrev, Fut>(
    entity: &Entity<InfiniteQueryResource<T, E>>,
    fetcher: FPrev,
    cx: &mut Context<C>,
) where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    C: 'static,
    FPrev: Fn(Option<&T>) -> Fut + 'static,
    Fut: std::future::Future<Output = Result<(T, bool), E>> + Send + 'static,
{
    spawn_page_fetch(entity, fetcher, PageDirection::Previous, cx);
}

/// Mints the `RequestId` from the bucket sequencer, begins the fetch, and
/// stores the task so a replacement fetch or entity drop aborts it.
pub(super) fn spawn_page_fetch<T, E, C, F, Fut>(
    entity: &Entity<InfiniteQueryResource<T, E>>,
    fetcher: F,
    direction: PageDirection,
    cx: &mut Context<C>,
) where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    C: 'static,
    F: Fn(Option<&T>) -> Fut + 'static,
    Fut: std::future::Future<Output = Result<(T, bool), E>> + Send + 'static,
{
    let weak = entity.downgrade();

    let key = entity.read_with(cx, |r, _| r.key().clone());
    let maybe_request_id = if cx.has_global::<QueryClient>() {
        cx.update_global::<QueryClient, _>(|client, _| {
            client.next_request_id_for_infinite_key::<T, E>(&key)
        })
    } else {
        None
    };

    let request_id = entity.update(cx, |resource, cx| {
        let now_ms = current_time_ms();
        let request_id = match direction {
            PageDirection::Next => resource.begin_fetch_next_with_id(maybe_request_id, now_ms),
            PageDirection::Previous => {
                resource.begin_fetch_previous_with_id(maybe_request_id, now_ms)
            }
        };
        if request_id.is_some() {
            cx.notify();
        }
        request_id
    });

    if let Some(request_id) = request_id {
        let running = maybe_request_id.map(|_| {
            cx.update_global::<QueryClient, _>(|client, _| {
                client.track_infinite_fetch::<T, E>(&key, request_id)
            })
        });
        let retry_policy = entity.read_with(cx, |r, _| r.retry_policy().clone());
        let task: gpui::Task<()> = cx.spawn(async move |_this, cx| {
            let _running = running;
            let run = PageFetch {
                entity: &weak,
                request_id,
                retry_policy: &retry_policy,
                direction,
            };
            run_fetch_page_with_id(run, &fetcher, cx).await;
        });
        entity.update(cx, |r, _| r.set_current_task(task));
    }
}
