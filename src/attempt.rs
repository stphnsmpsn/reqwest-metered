//! One HTTP attempt, recorded through a guard so cancellation cannot leak the in-flight count.

use std::{fmt::Write as _, time::Instant};

use prometheus_client::encoding::{EncodeLabelValue, LabelValueEncoder};

use crate::{Metrics, StatusLabel};

/// Low-cardinality route label for a request.
///
/// With the `middleware` feature, insert it into a request's extensions via
/// `reqwest_middleware::RequestBuilder::with_extension`; requests without one are labelled
/// [`UNKNOWN_ROUTE`]. The raw URL path is never used: it can embed credentials
/// (`/v2/<api-key>/...`) and has unbounded cardinality.
#[derive(Clone, Copy, Debug)]
pub struct RouteLabel(pub &'static str);

/// Fallback `path` label for requests carrying no [`RouteLabel`].
pub const UNKNOWN_ROUTE: &str = "unknown";

/// The `method` label per the OpenTelemetry `http.request.method` convention: the well-known
/// set verbatim, anything else collapsed to `_OTHER` so the label stays bounded.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum MethodLabel {
    Get,
    Head,
    Post,
    Put,
    Delete,
    Connect,
    Options,
    Trace,
    Patch,
    /// Any method outside the well-known set.
    Other,
}

impl MethodLabel {
    /// The label value as it appears in the exposition.
    pub fn as_str(self) -> &'static str {
        match self {
            MethodLabel::Get => "GET",
            MethodLabel::Head => "HEAD",
            MethodLabel::Post => "POST",
            MethodLabel::Put => "PUT",
            MethodLabel::Delete => "DELETE",
            MethodLabel::Connect => "CONNECT",
            MethodLabel::Options => "OPTIONS",
            MethodLabel::Trace => "TRACE",
            MethodLabel::Patch => "PATCH",
            MethodLabel::Other => "_OTHER",
        }
    }
}

impl From<&reqwest::Method> for MethodLabel {
    fn from(method: &reqwest::Method) -> Self {
        match *method {
            reqwest::Method::GET => MethodLabel::Get,
            reqwest::Method::HEAD => MethodLabel::Head,
            reqwest::Method::POST => MethodLabel::Post,
            reqwest::Method::PUT => MethodLabel::Put,
            reqwest::Method::DELETE => MethodLabel::Delete,
            reqwest::Method::CONNECT => MethodLabel::Connect,
            reqwest::Method::OPTIONS => MethodLabel::Options,
            reqwest::Method::TRACE => MethodLabel::Trace,
            reqwest::Method::PATCH => MethodLabel::Patch,
            _ => MethodLabel::Other,
        }
    }
}

impl EncodeLabelValue for MethodLabel {
    fn encode(&self, encoder: &mut LabelValueEncoder) -> Result<(), std::fmt::Error> {
        encoder.write_str(self.as_str())
    }
}

/// One in-flight HTTP attempt.
///
/// [`Attempt::begin`] increments `active_requests` and starts the clock; [`Attempt::finish`]
/// observes the duration with the response's status (or `error`) and releases the count. The
/// count is also released on drop, so a caller that gives up at an `.await` (a timeout, or hyper
/// dropping a handler when its downstream client disconnects) does not leave the gauge one
/// higher forever: a plain decrement after the await never runs on that path, and a gauge only
/// falls back to truth on process restart.
#[derive(Debug)]
pub struct Attempt {
    metrics: Metrics,
    method: MethodLabel,
    route: &'static str,
    start: Instant,
}

impl Attempt {
    /// Start an attempt: `active_requests` goes up, the clock starts.
    pub fn begin(metrics: &Metrics, method: MethodLabel, route: &'static str) -> Self {
        metrics.inc_active(method, route);
        Self {
            metrics: metrics.clone(),
            method,
            route,
            start: Instant::now(),
        }
    }

    /// Record the attempt's outcome: its status code, or `error` when no response arrived. The
    /// error type is generic so a `reqwest::Error` and a `reqwest_middleware::Error` both fit.
    pub fn finish<E>(self, result: &Result<reqwest::Response, E>) {
        let status = match result {
            Ok(response) => StatusLabel::from(response.status()),
            Err(_) => StatusLabel::Error,
        };
        let elapsed = self.start.elapsed().as_secs_f64();
        self.metrics
            .record_request(self.method, self.route, status, elapsed);
        // Dropping `self` releases the in-flight count.
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.metrics.dec_active(self.method, self.route);
    }
}
