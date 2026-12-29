use std::collections::VecDeque;
use std::future::Future;
use std::sync::Mutex;

use http::HeaderMap;

use super::responses::resp_200;
use crate::backend::{BackendResponse, Conditionals, HttpBackend, MaybeSend};

pub(crate) struct MockBackend {
    responses: Mutex<VecDeque<Result<BackendResponse, MockError>>>,
    calls: Mutex<usize>,
}

#[derive(Debug, thiserror::Error)]
#[error("mock backend error")]
pub(crate) struct MockError;

impl MockBackend {
    pub(crate) fn new(responses: Vec<Result<BackendResponse, MockError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            calls: Mutex::new(0),
        }
    }

    pub(crate) fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }

    pub(crate) fn remaining(&self) -> usize {
        self.responses.lock().unwrap().len()
    }

    pub(crate) fn pop_response(&self) -> Option<Result<BackendResponse, MockError>> {
        *self.calls.lock().unwrap() += 1;
        self.responses.lock().unwrap().pop_front()
    }
}

impl HttpBackend for MockBackend {
    type Error = MockError;

    fn forwards_request_headers(&self) -> bool {
        true
    }

    fn fetch(
        &self,
        _url: &str,
        _conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
        let next = self.pop_response();
        async move {
            match next {
                Some(Ok(r)) => Ok(r),
                Some(Err(e)) => Err(e),
                None => Err(MockError),
            }
        }
    }

    fn fetch_with_headers(
        &self,
        _url: &str,
        _conditionals: Conditionals,
        _request_headers: &HeaderMap,
    ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
        let next = self.pop_response();
        async move {
            match next {
                Some(Ok(r)) => Ok(r),
                Some(Err(e)) => Err(e),
                None => Err(MockError),
            }
        }
    }
}

pub(crate) struct FetchOnlyBackend {
    responses: Mutex<VecDeque<Result<BackendResponse, MockError>>>,
    calls: Mutex<usize>,
}

impl FetchOnlyBackend {
    pub(crate) fn new(responses: Vec<Result<BackendResponse, MockError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            calls: Mutex::new(0),
        }
    }

    pub(crate) fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

impl HttpBackend for FetchOnlyBackend {
    type Error = MockError;

    fn fetch(
        &self,
        _url: &str,
        _conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
        *self.calls.lock().unwrap() += 1;
        let next = self.responses.lock().unwrap().pop_front();
        async move { next.unwrap_or_else(|| Err(MockError)) }
    }
}

pub(crate) struct RecordingBackend {
    responses: Mutex<VecDeque<Result<BackendResponse, MockError>>>,
    calls: Mutex<usize>,
    conditionals_seen: Mutex<Vec<Conditionals>>,
    headers_seen: Mutex<Vec<HeaderMap>>,
}

impl RecordingBackend {
    pub(crate) fn new(responses: Vec<Result<BackendResponse, MockError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            calls: Mutex::new(0),
            conditionals_seen: Mutex::new(Vec::new()),
            headers_seen: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }

    pub(crate) fn conditionals_seen(&self) -> Vec<Conditionals> {
        self.conditionals_seen.lock().unwrap().clone()
    }

    pub(crate) fn headers_seen(&self) -> Vec<HeaderMap> {
        self.headers_seen.lock().unwrap().clone()
    }

    pub(crate) fn pop_response(
        &self,
        conditionals: Conditionals,
        headers: HeaderMap,
    ) -> Option<Result<BackendResponse, MockError>> {
        *self.calls.lock().unwrap() += 1;
        self.conditionals_seen.lock().unwrap().push(conditionals);
        self.headers_seen.lock().unwrap().push(headers);
        self.responses.lock().unwrap().pop_front()
    }
}

impl HttpBackend for RecordingBackend {
    type Error = MockError;

    fn forwards_request_headers(&self) -> bool {
        true
    }

    fn fetch(
        &self,
        _url: &str,
        conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
        let next = self.pop_response(conditionals, HeaderMap::new());
        async move { next.unwrap_or_else(|| Err(MockError)) }
    }

    fn fetch_with_headers(
        &self,
        _url: &str,
        conditionals: Conditionals,
        request_headers: &HeaderMap,
    ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
        let next = self.pop_response(conditionals, request_headers.clone());
        async move { next.unwrap_or_else(|| Err(MockError)) }
    }
}

pub(crate) struct GeneratingBackend {
    calls: Mutex<Vec<String>>,
}

impl GeneratingBackend {
    pub(crate) fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    pub(crate) fn count(&self, url: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| seen.as_str() == url)
            .count()
    }
}

impl HttpBackend for GeneratingBackend {
    type Error = MockError;

    fn fetch(
        &self,
        url: &str,
        _conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
        self.calls.lock().unwrap().push(url.to_string());
        let resp = resp_200(url, "max-age=600");
        async move { Ok(resp) }
    }
}

pub(crate) enum Step {
    Gated(tokio::sync::oneshot::Receiver<BackendResponse>),
    Ready(BackendResponse),
}

pub(crate) struct InterleavedBackend {
    pub(crate) steps: Mutex<VecDeque<Step>>,
    pub(crate) started: tokio::sync::mpsc::UnboundedSender<String>,
}

impl InterleavedBackend {
    pub(crate) fn pop_step(&self, url: &str) -> Option<Step> {
        let step = self.steps.lock().unwrap().pop_front();
        let _ = self.started.send(url.to_string());
        step
    }
}

impl HttpBackend for InterleavedBackend {
    type Error = MockError;

    fn forwards_request_headers(&self) -> bool {
        true
    }

    fn fetch(
        &self,
        url: &str,
        _conditionals: Conditionals,
    ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
        let step = self.pop_step(url);
        async move {
            match step {
                Some(Step::Ready(resp)) => Ok(resp),
                Some(Step::Gated(rx)) => rx.await.map_err(|_| MockError),
                None => Err(MockError),
            }
        }
    }

    fn fetch_with_headers(
        &self,
        url: &str,
        _conditionals: Conditionals,
        _request_headers: &HeaderMap,
    ) -> impl Future<Output = Result<BackendResponse, MockError>> + MaybeSend {
        let step = self.pop_step(url);
        async move {
            match step {
                Some(Step::Ready(resp)) => Ok(resp),
                Some(Step::Gated(rx)) => rx.await.map_err(|_| MockError),
                None => Err(MockError),
            }
        }
    }
}
