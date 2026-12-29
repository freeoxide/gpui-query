use gpui::{BorrowAppContext as _, TestAppContext};

use crate::client::QueryClient;
use crate::core::*;
use crate::tests::test_support::*;

#[gpui::test]
fn test_gc_zero_ttl_swr_survives_stale_window_then_evicts(cx: &mut TestAppContext) {
    setup_query_client_with_gc(cx, 1_000);
    let key = QueryKey::from("swr_zero_gc");
    let completed_at = crate::client::current_time_ms() + 10_000;
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            let policy = CachePolicy::StaleWhileRevalidate {
                ttl_ms: 0,
                stale_ms: 60_000,
            };
            let entity = client.resource_with_policies::<String, QueryError>(
                key.clone(),
                policy,
                RequestPolicy::LatestWins,
                cx,
            );
            entity.update(cx, |r, _| r.apply_success("data".to_string(), completed_at));
            drop(entity);
        });
    });
    cx.update(|cx| {
        cx.update_global::<QueryClient, _>(|client, cx| {
            client.gc_with_time(completed_at + 10_000, cx);
            assert!(
                client.query::<String, QueryError>(&key).is_some(),
                "zero-ttl SWR resource inside the stale window must survive GC"
            );

            client.gc_with_time(completed_at + 60_001, cx);
            assert!(
                client.query::<String, QueryError>(&key).is_none(),
                "zero-ttl SWR resource past the stale window should be evicted"
            );
        });
    });
}
