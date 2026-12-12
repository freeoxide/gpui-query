//! The retry loop's `Fn(&V)` mutator borrows the variables from the stored
//! `Arc<V>` (no `V::clone` per retry); the `Fn(V)` public entrypoints adapt
//! at the call site.

use std::sync::Arc;

use crate::core::{MutationResource, RetryPolicy};

use super::super::options::MutationCallbacks;

use crate::hook::read_entity;

/// Retries via `increment_retry()` + `prepare_retry()` so observers never
/// see a transient Failure between attempts; only exhausted retries reach
/// `complete_failure()`. Stops once Loading ends; intermediate calls don't notify.
pub(super) async fn run_mutation_loop<V, T, E, F, Fut>(
    weak: &gpui::WeakEntity<MutationResource<V, T, E>>,
    variables: Arc<V>,
    mutator: F,
    retry_policy: &RetryPolicy,
    callbacks: Option<MutationCallbacks<T, E>>,
    cx: &mut gpui::AsyncApp,
) where
    V: Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
    F: Fn(&V) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, E>> + Send + 'static,
{
    let needs_data =
        |cb: &MutationCallbacks<T, E>| cb.on_success.is_some() || cb.on_settled.is_some();
    let captured_generation = weak
        .upgrade()
        .and_then(|entity| read_entity(&entity, cx, |r, _| r.generation()));
    let mut attempt: u32 = 0;

    loop {
        let result = mutator(&*variables).await;

        match result {
            Ok(data) => {
                let Some(entity) = weak.upgrade() else {
                    if let Some(ref cb) = callbacks
                        && let Some(ref f) = cb.on_settled
                    {
                        f(None, None);
                    }
                    return;
                };

                let data_for_callback = callbacks
                    .as_ref()
                    .is_some_and(needs_data)
                    .then(|| data.clone());
                let mut wrote = false;
                let _ = entity.update(cx, |resource, cx| {
                    if captured_generation != Some(resource.generation()) || !resource.is_loading()
                    {
                        return;
                    }
                    wrote = true;
                    resource.complete_success_at(data, crate::client::current_time_ms());
                    resource.reset_retry_count();
                    cx.notify();
                    #[cfg(feature = "persist")]
                    cx.default_global::<crate::client::CacheMutation>();
                });

                if !wrote {
                    let terminal = terminal_error(&entity, cx);
                    fire_error_callbacks(&callbacks, &terminal);
                    return;
                }

                // Fire outside the entity borrow so callbacks can call entity.update().
                if let Some(ref cb) = callbacks {
                    if let Some(ref d) = data_for_callback
                        && let Some(ref f) = cb.on_success
                    {
                        f(d);
                    }
                    if let Some(ref f) = cb.on_settled {
                        f(data_for_callback.as_ref(), None);
                    }
                }

                return;
            }
            Err(error) => {
                let error_for_callback = callbacks
                    .as_ref()
                    .is_some_and(|cb| cb.on_error.is_some() || cb.on_settled.is_some())
                    .then(|| error.clone());

                if retry_policy.should_retry(attempt) {
                    let delay_ms = retry_policy.delay_for_attempt(attempt);

                    let Some(entity) = weak.upgrade() else {
                        fire_error_callbacks(&callbacks, &error_for_callback);
                        return;
                    };
                    let mut current = false;
                    let _ = entity.update(cx, |resource, _cx| {
                        if captured_generation != Some(resource.generation())
                            || !resource.is_loading()
                        {
                            return;
                        }
                        current = true;
                        resource.increment_retry();
                    });
                    if !current {
                        let terminal = terminal_error(&entity, cx);
                        fire_error_callbacks(&callbacks, &terminal);
                        return;
                    }

                    if delay_ms > 0 {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(delay_ms))
                            .await;
                    }

                    let Some(entity) = weak.upgrade() else {
                        fire_error_callbacks(&callbacks, &error_for_callback);
                        return;
                    };
                    let mut current = false;
                    let _ = entity.update(cx, |resource, _cx| {
                        if captured_generation != Some(resource.generation())
                            || !resource.is_loading()
                        {
                            return;
                        }
                        current = true;
                        resource.prepare_retry();
                    });
                    if !current {
                        let terminal = terminal_error(&entity, cx);
                        fire_error_callbacks(&callbacks, &terminal);
                        return;
                    }

                    attempt += 1;
                } else {
                    let mut wrote = false;
                    if let Some(entity) = weak.upgrade() {
                        let _ = entity.update(cx, |resource, cx| {
                            if captured_generation != Some(resource.generation())
                                || !resource.is_loading()
                            {
                                return;
                            }
                            wrote = true;
                            resource.complete_failure_at(error, crate::client::current_time_ms());
                            resource.reset_retry_count();
                            cx.notify();
                            #[cfg(feature = "persist")]
                            cx.default_global::<crate::client::CacheMutation>();
                        });
                        if !wrote {
                            let terminal = terminal_error(&entity, cx);
                            fire_error_callbacks(&callbacks, &terminal);
                            return;
                        }
                    }

                    fire_error_callbacks(&callbacks, &error_for_callback);
                    return;
                }
            }
        }
    }
}

fn terminal_error<V, T, E>(
    entity: &gpui::Entity<MutationResource<V, T, E>>,
    cx: &gpui::AsyncApp,
) -> Option<E>
where
    V: 'static,
    T: 'static,
    E: Clone + 'static,
{
    read_entity(entity, cx, |r, _| r.error().cloned()).flatten()
}

/// Fires `on_error` / `on_settled` whether or not the entity survived.
fn fire_error_callbacks<T, E>(
    callbacks: &Option<MutationCallbacks<T, E>>,
    error_for_callback: &Option<E>,
) {
    if let Some(cb) = callbacks {
        if let Some(ec) = error_for_callback
            && let Some(ref f) = cb.on_error
        {
            f(ec);
        }
        if let Some(ref f) = cb.on_settled {
            f(None, error_for_callback.as_ref());
        }
    }
}
