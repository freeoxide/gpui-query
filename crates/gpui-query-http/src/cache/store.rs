use std::collections::HashMap;

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue};

use super::Served;
use super::freshness::policy_from_meta;
use super::vary::variant_matches;
use crate::CacheMeta;

#[derive(Clone)]
pub(crate) struct Variant {
    pub(crate) meta: CacheMeta,
    pub(crate) body: Bytes,
    pub(crate) last_used: u64,
    pub(crate) stored_seq: u64,
    pub(crate) vary_fields: Vec<HeaderName>,
    pub(crate) snapshot: Vec<Vec<HeaderValue>>,
}

#[derive(Clone)]
pub(super) struct SelectedVariant {
    pub(super) meta: CacheMeta,
    pub(super) body: Bytes,
    pub(super) stored_seq: u64,
    pub(super) vary_fields: Vec<HeaderName>,
    pub(super) snapshot: Vec<Vec<HeaderValue>>,
}

impl From<&Variant> for SelectedVariant {
    fn from(variant: &Variant) -> Self {
        Self {
            meta: variant.meta.clone(),
            body: variant.body.clone(),
            stored_seq: variant.stored_seq,
            vary_fields: variant.vary_fields.clone(),
            snapshot: variant.snapshot.clone(),
        }
    }
}

impl Variant {
    pub(super) fn served(&self) -> Served {
        served(&self.body, &self.meta)
    }
}

impl SelectedVariant {
    pub(super) fn served(&self) -> Served {
        served(&self.body, &self.meta)
    }
}

fn served(body: &Bytes, meta: &CacheMeta) -> Served {
    (body.clone(), policy_from_meta(meta), Some(meta.clone()))
}

pub(crate) struct Inner {
    pub(crate) entries: HashMap<String, Vec<Variant>>,
    pub(crate) seq: u64,
}

impl Inner {
    fn total_variants(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }

    pub(super) fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.saturating_add(1);
        self.seq
    }

    fn evict_oldest(&mut self) -> bool {
        let mut oldest: Option<(&String, usize, u64)> = None;
        for (url, variants) in &self.entries {
            for (index, variant) in variants.iter().enumerate() {
                if oldest
                    .as_ref()
                    .is_none_or(|(_, _, last_used)| variant.last_used < *last_used)
                {
                    oldest = Some((url, index, variant.last_used));
                }
            }
        }
        let Some((url, index, _)) = oldest else {
            return false;
        };
        let url = url.clone();
        let emptied = if let Some(variants) = self.entries.get_mut(&url) {
            variants.remove(index);
            variants.is_empty()
        } else {
            false
        };
        if emptied {
            self.entries.remove(&url);
        }
        true
    }

    pub(super) fn evict_while(&mut self, over_cap: impl Fn(usize) -> bool) {
        let mut total = self.total_variants();
        while over_cap(total) {
            if !self.evict_oldest() {
                break;
            }
            total = total.saturating_sub(1);
        }
    }

    pub(super) fn upsert(&mut self, url: &str, incoming: Variant, max_entries: Option<usize>) {
        if let Some(variants) = self.entries.get_mut(url)
            && let Some(variant) = variants
                .iter_mut()
                .find(|v| v.vary_fields == incoming.vary_fields && v.snapshot == incoming.snapshot)
        {
            variant.meta = incoming.meta;
            variant.body = incoming.body;
            variant.last_used = incoming.last_used;
            variant.stored_seq = incoming.stored_seq;
            return;
        }
        if let Some(cap) = max_entries {
            self.evict_while(|total| total >= cap);
        }
        self.entries
            .entry(url.to_string())
            .or_default()
            .push(incoming);
    }
}

pub(super) fn best_variant_index(
    variants: &[Variant],
    request_headers: &HeaderMap,
) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (index, variant) in variants.iter().enumerate() {
        if !variant_matches(variant, request_headers) {
            continue;
        }
        if best.is_none_or(|best_index| {
            (variant.stored_seq, variant.meta.stored_at)
                > (
                    variants[best_index].stored_seq,
                    variants[best_index].meta.stored_at,
                )
        }) {
            best = Some(index);
        }
    }
    best
}

fn same_meta(a: &CacheMeta, b: &CacheMeta) -> bool {
    a.etag == b.etag
        && a.last_modified == b.last_modified
        && a.stored_at == b.stored_at
        && a.fresh_for == b.fresh_for
        && a.stale_for == b.stale_for
}

pub(super) fn same_variant(variant: &Variant, selected: &SelectedVariant) -> bool {
    same_meta(&variant.meta, &selected.meta)
        && variant.stored_seq == selected.stored_seq
        && variant.vary_fields == selected.vary_fields
        && variant.snapshot == selected.snapshot
}

pub(super) fn find_variant_mut<'a>(
    inner: &'a mut Inner,
    url: &str,
    selected: &SelectedVariant,
) -> Option<&'a mut Variant> {
    inner
        .entries
        .get_mut(url)?
        .iter_mut()
        .find(|variant| same_variant(variant, selected))
}

pub(super) fn remove_selected(inner: &mut Inner, url: &str, selected: &SelectedVariant) {
    let emptied = if let Some(variants) = inner.entries.get_mut(url) {
        if let Some(index) = variants.iter().position(|v| same_variant(v, selected)) {
            variants.remove(index);
        }
        variants.is_empty()
    } else {
        false
    };
    if emptied {
        inner.entries.remove(url);
    }
}
