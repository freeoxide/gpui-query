use http::{HeaderMap, HeaderName, HeaderValue};

use super::store::Variant;

pub(super) enum VaryParse {
    Absent,
    Star,
    Malformed,
    Fields(Vec<HeaderName>),
}

pub(super) struct VaryKey {
    pub(super) fields: Vec<HeaderName>,
    pub(super) snapshot: Vec<Vec<HeaderValue>>,
}

pub(super) fn parse_vary(headers: &HeaderMap) -> VaryParse {
    let mut fields = Vec::new();
    let mut seen = false;
    for value in &headers.get_all(http::header::VARY) {
        seen = true;
        if value.as_bytes().iter().any(|b| !b.is_ascii()) {
            return VaryParse::Malformed;
        }
        let Ok(raw) = std::str::from_utf8(value.as_bytes()) else {
            return VaryParse::Malformed;
        };
        for token in raw.split(',') {
            let token = token.trim_matches(|c: char| c.is_ascii_whitespace());
            if token.is_empty() {
                continue;
            }
            if token == "*" {
                return VaryParse::Star;
            }
            let Ok(name) = HeaderName::from_bytes(token.as_bytes()) else {
                return VaryParse::Malformed;
            };
            fields.push(name);
        }
    }
    if !seen {
        return VaryParse::Absent;
    }
    fields.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    fields.dedup();
    VaryParse::Fields(fields)
}

fn request_values(headers: &HeaderMap, name: &HeaderName) -> Vec<HeaderValue> {
    headers.get_all(name).iter().cloned().collect()
}

pub(super) fn snapshot_from(headers: &HeaderMap, fields: &[HeaderName]) -> Vec<Vec<HeaderValue>> {
    fields
        .iter()
        .map(|name| request_values(headers, name))
        .collect()
}

pub(super) fn variant_matches(variant: &Variant, request_headers: &HeaderMap) -> bool {
    variant
        .vary_fields
        .iter()
        .zip(&variant.snapshot)
        .all(|(name, stored)| request_values(request_headers, name) == *stored)
}
