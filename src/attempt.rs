//! One HTTP attempt, recorded through a guard so cancellation cannot leak the in-flight count.

use std::{fmt::Write as _, time::Instant};

use prometheus_client::encoding::{EncodeLabelValue, LabelValueEncoder};

use crate::{MethodLabel, Metrics, StatusLabel};

/// Low-cardinality route label for a request: an operation id or a route template, never the
/// request URL, which can embed credentials (`/v2/<api-key>/...`) and has unbounded cardinality.
///
/// With the `middleware` feature, insert it into a request's extensions via
/// `reqwest_middleware::RequestBuilder::with_extension`; requests without one are labelled
/// [`RouteLabel::UNKNOWN`].
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct RouteLabel(pub &'static str);

impl RouteLabel {
    /// The `path` label for requests carrying no route label.
    pub const UNKNOWN: RouteLabel = RouteLabel("unknown");
}

impl EncodeLabelValue for RouteLabel {
    fn encode(&self, encoder: &mut LabelValueEncoder) -> Result<(), std::fmt::Error> {
        encoder.write_str(self.0)
    }
}

/// One in-flight HTTP attempt.
///
/// The in-flight gauge can only move through a guard, so it cannot be left unbalanced:
///
/// ```compile_fail
/// let metrics = reqwest_metered::Families::default().module("m");
/// metrics.inc_active(reqwest_metered::MethodLabel::Get, reqwest_metered::RouteLabel("r"));
/// ```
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
    route: RouteLabel,
    start: Instant,
}

impl Attempt {
    /// Start an attempt: `active_requests` goes up, the clock starts.
    pub fn begin(metrics: &Metrics, method: MethodLabel, route: RouteLabel) -> Self {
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
