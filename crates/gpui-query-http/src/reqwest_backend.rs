//! A [`HttpBackend`] over `reqwest`, enabled via the crate's `reqwest`
//! feature; any client that can perform a conditional `GET` can implement
//! the trait instead.

use std::future::Future;

use http::HeaderMap;
use http::header::HeaderValue;

use crate::backend::{BackendResponse, Conditionals, HttpBackend, MaybeSend};

/// A [`HttpBackend`] over a caller-configured [`reqwest::Client`], reused
/// across requests as `reqwest` intends.
pub struct ReqwestBackend(pub reqwest::Client);

impl ReqwestBackend {
    /// Wraps a pre-configured client; `ReqwestBackend(client)` also works.
    pub fn from_client(client: reqwest::Client) -> Self {
        Self(client)
    }

    // Built eagerly by callers so the returned future stays Send where RequestBuilder is not.
    fn build_request(
        &self,
        url: &str,
        conditionals: Conditionals,
        request_headers: Option<&HeaderMap>,
    ) -> reqwest::RequestBuilder {
        let mut map = request_headers.cloned().unwrap_or_default();
        map.remove(http::header::IF_NONE_MATCH);
        map.remove(http::header::IF_MODIFIED_SINCE);
        if let Some(etag) = conditionals.if_none_match
            && let Ok(value) = HeaderValue::from_str(&etag)
        {
            map.insert(http::header::IF_NONE_MATCH, value);
        }
        if let Some(since) = conditionals.if_modified_since
            && let Ok(value) = HeaderValue::from_str(&since)
        {
            map.insert(http::header::IF_MODIFIED_SINCE, value);
        }
        self.0.get(url).headers(map)
    }

    async fn send(req: reqwest::RequestBuilder) -> Result<BackendResponse, reqwest::Error> {
        let mut resp = req.send().await?;
        let status = resp.status().as_u16();
        let headers = std::mem::take(resp.headers_mut());
        let body = resp.bytes().await?;
        Ok(BackendResponse {
            status,
            headers,
            body,
        })
    }
}

impl HttpBackend for ReqwestBackend {
    type Error = reqwest::Error;

    fn forwards_request_headers(&self) -> bool {
        true
    }

    fn fetch(
        &self,
        url: &str,
        conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, reqwest::Error>> + MaybeSend {
        let req = self.build_request(url, conditionals, None);
        async move { Self::send(req).await }
    }

    fn fetch_with_headers(
        &self,
        url: &str,
        conditionals: Conditionals,
        request_headers: &HeaderMap,
    ) -> impl Future<Output = Result<BackendResponse, reqwest::Error>> + MaybeSend {
        let req = self.build_request(url, conditionals, Some(request_headers));
        async move { Self::send(req).await }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_if_none_match_is_replaced_by_cache_etag() {
        let backend = ReqwestBackend::from_client(reqwest::Client::new());
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::IF_NONE_MATCH,
            HeaderValue::from_static("\"caller-tag\""),
        );
        let conditionals = Conditionals {
            if_none_match: Some("\"cache-tag\"".to_string()),
            if_modified_since: None,
        };
        let request = backend
            .build_request("https://example.test/data", conditionals, Some(&headers))
            .build()
            .unwrap();
        let values: Vec<_> = request
            .headers()
            .get_all(http::header::IF_NONE_MATCH)
            .iter()
            .collect();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0], &HeaderValue::from_static("\"cache-tag\""));
    }

    #[test]
    fn caller_conditionals_are_stripped_when_cache_has_none() {
        let backend = ReqwestBackend::from_client(reqwest::Client::new());
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::IF_NONE_MATCH,
            HeaderValue::from_static("\"caller-tag\""),
        );
        headers.insert(
            http::header::IF_MODIFIED_SINCE,
            HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT"),
        );
        headers.insert(
            http::header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("en"),
        );
        let request = backend
            .build_request(
                "https://example.test/data",
                Conditionals::default(),
                Some(&headers),
            )
            .build()
            .unwrap();
        assert!(request.headers().get(http::header::IF_NONE_MATCH).is_none());
        assert!(
            request
                .headers()
                .get(http::header::IF_MODIFIED_SINCE)
                .is_none()
        );
        assert_eq!(
            request
                .headers()
                .get(http::header::ACCEPT_LANGUAGE)
                .unwrap(),
            &HeaderValue::from_static("en")
        );
    }
}
