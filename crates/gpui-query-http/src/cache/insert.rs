use bytes::Bytes;
use gpui_query::core::CachePolicy;

use super::freshness::{
    backdated_stored_at, current_age, fresh_for_from_policy, header_str, stale_for_from_policy,
};
use super::store::{SelectedVariant, Variant, remove_selected};
use super::vary::{VaryParse, parse_vary, snapshot_from};
use super::{CacheRequest, HttpCache, HttpError, Served, Timing};
use crate::backend::{BackendResponse, HttpBackend};
use crate::{CacheMeta, cache_policy_from_headers};

impl<B: HttpBackend> HttpCache<B> {
    pub(super) fn store_fresh(
        &self,
        request: &CacheRequest<'_>,
        resp: BackendResponse,
        selected: Option<&SelectedVariant>,
        timing: Timing,
    ) -> Result<Served, HttpError> {
        let BackendResponse { headers, body, .. } = resp;
        let vary_fields = match parse_vary(&headers) {
            VaryParse::Absent => Vec::new(),
            VaryParse::Fields(fields) => fields,
            VaryParse::Star | VaryParse::Malformed => {
                let mut inner = self.lock()?;
                inner.entries.remove(request.url);
                return Ok((body, CachePolicy::NoCache, None));
            }
        };
        let remove_selected_variant = |body: Bytes| -> Result<Served, HttpError> {
            if let Some(selected) = selected {
                let mut inner = self.lock()?;
                remove_selected(&mut inner, request.url, selected);
            }
            Ok((body, CachePolicy::NoCache, None))
        };
        let Ok(policy) = cache_policy_from_headers(&headers) else {
            return remove_selected_variant(body);
        };

        if policy == CachePolicy::NoCache {
            return remove_selected_variant(body);
        }

        if !self.backend.forwards_request_headers()
            && !request.headers.is_empty()
            && !vary_fields.is_empty()
        {
            return remove_selected_variant(body);
        }

        if let Some(cap) = self.max_body_bytes
            && body.len() > cap
        {
            return remove_selected_variant(body);
        }

        if self.max_entries == Some(0) {
            return remove_selected_variant(body);
        }

        let meta = CacheMeta {
            etag: header_str(&headers, "etag"),
            last_modified: header_str(&headers, "last-modified"),
            stored_at: backdated_stored_at(
                timing.response_time,
                current_age(&headers, timing.request_time, timing.response_time),
            ),
            fresh_for: fresh_for_from_policy(policy),
            stale_for: stale_for_from_policy(policy),
        };
        let snapshot = snapshot_from(request.headers, &vary_fields);
        let selected_differs = selected.is_some_and(|selected| {
            selected.vary_fields != vary_fields || selected.snapshot != snapshot
        });

        {
            let mut inner = self.lock()?;
            let seq = inner.next_seq();
            let incoming = Variant {
                meta: meta.clone(),
                body: body.clone(),
                last_used: seq,
                stored_seq: seq,
                vary_fields,
                snapshot,
            };
            inner.upsert(request.url, incoming, self.max_entries);
            if selected_differs && let Some(selected) = selected {
                remove_selected(&mut inner, request.url, selected);
            }
        }

        Ok((body, policy, Some(meta)))
    }
}
