use http::HeaderMap;

use super::freshness::{RefreshOutcome, policy_from_meta, refresh_outcome};
use super::store::{SelectedVariant, Variant, find_variant_mut, remove_selected, same_variant};
use super::vary::{VaryKey, VaryParse, parse_vary, snapshot_from};
use super::{CacheRequest, HttpCache, HttpError, Served, Timing};
use crate::CacheMeta;
use crate::backend::HttpBackend;
use gpui_query::core::CachePolicy;

impl<B: HttpBackend> HttpCache<B> {
    pub(super) fn apply_not_modified(
        &self,
        request: &CacheRequest<'_>,
        headers: &HeaderMap,
        selected: &SelectedVariant,
        timing: Timing,
    ) -> Result<Served, HttpError> {
        let vary = parse_vary(headers);
        // `Vary: *` or malformed `Vary` on a `304` evicts even when `Cache-Control` gates the refresh:
        // matching safety outranks freshness bookkeeping.
        if matches!(vary, VaryParse::Star | VaryParse::Malformed) {
            return self.evict_and_serve(request.url, selected);
        }
        let new_meta = match refresh_outcome(
            headers,
            &selected.meta,
            timing.request_time,
            timing.response_time,
        ) {
            RefreshOutcome::Forbidding => return self.evict_and_serve(request.url, selected),
            RefreshOutcome::Gated => return self.touch_and_serve(request.url, selected),
            RefreshOutcome::Refresh(new_meta) => new_meta,
        };
        let rekey = match vary {
            VaryParse::Fields(fields) => {
                let snapshot = snapshot_from(request.headers, &fields);
                Some(VaryKey { fields, snapshot })
            }
            _ => None,
        };
        if !self.backend.forwards_request_headers()
            && !request.headers.is_empty()
            && rekey.as_ref().is_some_and(|key| !key.fields.is_empty())
        {
            return self.evict_and_serve(request.url, selected);
        }
        self.store_refreshed(request.url, selected, new_meta, rekey)
    }

    fn evict_and_serve(&self, url: &str, selected: &SelectedVariant) -> Result<Served, HttpError> {
        let mut inner = self.lock()?;
        remove_selected(&mut inner, url, selected);
        Ok((selected.body.clone(), CachePolicy::NoCache, None))
    }

    fn touch_and_serve(&self, url: &str, selected: &SelectedVariant) -> Result<Served, HttpError> {
        let mut inner = self.lock()?;
        let seq = inner.next_seq();
        if let Some(variant) = find_variant_mut(&mut inner, url, selected) {
            variant.last_used = seq;
        }
        Ok(selected.served())
    }

    fn store_refreshed(
        &self,
        url: &str,
        selected: &SelectedVariant,
        new_meta: CacheMeta,
        rekey: Option<VaryKey>,
    ) -> Result<Served, HttpError> {
        {
            let mut inner = self.lock()?;
            let seq = inner.next_seq();
            if let Some(variants) = inner.entries.get_mut(url)
                && let Some(found) = variants.iter().position(|v| same_variant(v, selected))
            {
                let pos = match &rekey {
                    Some(key) => remove_rekey_collisions(variants, found, key),
                    None => found,
                };
                let variant = &mut variants[pos];
                variant.meta = new_meta.clone();
                if let Some(key) = rekey {
                    variant.vary_fields = key.fields;
                    variant.snapshot = key.snapshot;
                }
                variant.last_used = seq;
                variant.stored_seq = seq;
                return Ok((
                    selected.body.clone(),
                    policy_from_meta(&new_meta),
                    Some(new_meta),
                ));
            }
        }
        Ok(selected.served())
    }
}

fn remove_rekey_collisions(variants: &mut Vec<Variant>, mut keep: usize, key: &VaryKey) -> usize {
    let mut i = variants.len();
    while i > 0 {
        i -= 1;
        if i != keep
            && variants[i].vary_fields == key.fields
            && variants[i].snapshot == key.snapshot
        {
            variants.remove(i);
            if i < keep {
                keep -= 1;
            }
        }
    }
    keep
}
