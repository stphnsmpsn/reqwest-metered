// Derived from apyx-labs/toolkit (crates/apyx-reqwest-middleware), Apache-2.0. Modified.

//! HTTP client metrics following the OpenTelemetry HTTP-client semantic conventions, emitted via
//! [`prometheus_client`]. Recording happens per attempt, so a client that sits inside a retry
//! layer sees every individual request with its real status.

use std::{borrow::Cow, fmt::Write as _};

use prometheus_client::{
    encoding::{EncodeLabelSet, EncodeLabelValue, LabelValueEncoder},
    metrics::{counter::Counter, family::Family, gauge::Gauge, histogram::Histogram},
    registry::Registry,
};

use crate::RouteLabel;

/// Histogram buckets for request duration, in seconds.
const DURATION_BUCKETS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// The `status_code` label: the HTTP status, or `error` for an attempt that produced no response
/// (timeout, connection refused, decode failure, ...).
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum StatusLabel {
    /// The HTTP status code of a response.
    Code(u16),
    /// No response: timeout, connection failure, or a middleware error.
    Error,
}

impl EncodeLabelValue for StatusLabel {
    fn encode(&self, encoder: &mut LabelValueEncoder) -> Result<(), std::fmt::Error> {
        match self {
            StatusLabel::Code(code) => write!(encoder, "{code}"),
            StatusLabel::Error => encoder.write_str("error"),
        }
    }
}

impl From<reqwest::StatusCode> for StatusLabel {
    fn from(status: reqwest::StatusCode) -> Self {
        StatusLabel::Code(status.as_u16())
    }
}

/// The `method` label per the OpenTelemetry `http.request.method` convention: the well-known
/// set verbatim, anything else collapsed to `_OTHER` so the label stays bounded.
///
/// The well-known set may grow (`QUERY` is in standardisation), so the enum is non-exhaustive
/// and a match outside this crate needs a wildcard arm:
///
/// ```compile_fail
/// use reqwest_metered::MethodLabel;
/// fn f(m: MethodLabel) -> &'static str {
///     match m {
///         MethodLabel::Get | MethodLabel::Head | MethodLabel::Post | MethodLabel::Put
///         | MethodLabel::Delete | MethodLabel::Connect | MethodLabel::Options
///         | MethodLabel::Trace | MethodLabel::Patch => "known",
///         MethodLabel::Other => "other",
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
#[non_exhaustive]
pub enum MethodLabel {
    /// `GET`
    Get,
    /// `HEAD`
    Head,
    /// `POST`
    Post,
    /// `PUT`
    Put,
    /// `DELETE`
    Delete,
    /// `CONNECT`
    Connect,
    /// `OPTIONS`
    Options,
    /// `TRACE`
    Trace,
    /// `PATCH`
    Patch,
    /// Any method outside the well-known set.
    Other,
}

impl MethodLabel {
    /// The label value as it appears in the exposition.
    // Hand-written rather than a strum derive: one irregular value (`_OTHER`) and no extra
    // dependency for a crate this small.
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

/// Labels for a completed request attempt.
///
/// `module` identifies which client emitted the series. `method` is a closed set and `path` is
/// a [`RouteLabel`], never the request URL.
#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct RequestLabels {
    module: Cow<'static, str>,
    method: MethodLabel,
    path: RouteLabel,
    status_code: StatusLabel,
}

/// Labels for in-flight requests and retries (no status code yet).
#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct AttemptLabels {
    module: Cow<'static, str>,
    method: MethodLabel,
    path: RouteLabel,
}

/// The HTTP client metric families, shared by every client in a process.
///
/// A family may only be registered once per registry (duplicate families are invalid
/// exposition), so all clients record into this one set and tell their series apart by the
/// `module` label: create one `Families`, register it once, and hand each client a [`Metrics`]
/// handle via [`Families::module`].
///
/// Cloning is cheap: each [`Family`] is an `Arc`-backed handle onto the same state.
#[derive(Clone, Debug)]
pub struct Families {
    /// Per-attempt request duration. Its `_count` (sliced by `status_code`) subsumes a
    /// request/error counter; `_sum` and the buckets give latency.
    duration: Family<RequestLabels, Histogram>,
    /// In-flight requests.
    active_requests: Family<AttemptLabels, Gauge>,
    /// Retry attempts (attempts after the first for a logical request).
    retries: Family<AttemptLabels, Counter>,
}

impl Default for Families {
    fn default() -> Self {
        Self {
            duration: Family::new_with_constructor(|| {
                Histogram::new(DURATION_BUCKETS.iter().copied())
            }),
            active_requests: Family::default(),
            retries: Family::default(),
        }
    }
}

impl Families {
    /// A recording handle for one client, emitting series labelled `module=<module>` into these
    /// shared families.
    pub fn module(&self, module: impl Into<Cow<'static, str>>) -> Metrics {
        Metrics {
            module: module.into(),
            families: self.clone(),
        }
    }

    /// Register all families into `registry`. Call once per registry: every [`Metrics`] handle
    /// derived from this set records into the same families. To namespace the series, pass
    /// `registry.sub_registry_with_prefix("http_client")`. The counter's `_total` suffix is
    /// added by the encoder.
    pub fn register(&self, registry: &mut Registry) {
        registry.register(
            "request_duration_seconds",
            "Duration of HTTP client request attempts",
            self.duration.clone(),
        );
        registry.register(
            "active_requests",
            "In-flight HTTP client requests",
            self.active_requests.clone(),
        );
        registry.register(
            "retries",
            "HTTP client retry attempts",
            self.retries.clone(),
        );
    }
}

/// One client's recording handle: [`Families`] plus the `module` label value its series carry.
///
/// Handles come only from [`Families::module`], so every client in a process records into one
/// family set and a second client can never create a duplicate family:
///
/// ```compile_fail
/// let metrics = reqwest_metered::Metrics::new("m");
/// ```
#[derive(Clone, Debug)]
pub struct Metrics {
    module: Cow<'static, str>,
    families: Families,
}

impl Metrics {
    /// The families this handle records into, for registration.
    pub fn families(&self) -> &Families {
        &self.families
    }

    /// The `module` label value this handle records under.
    pub fn module(&self) -> &str {
        &self.module
    }

    /// Record a completed attempt's status and duration.
    pub fn record_request(
        &self,
        method: MethodLabel,
        path: RouteLabel,
        status: StatusLabel,
        elapsed_secs: f64,
    ) {
        self.families
            .duration
            .get_or_create(&RequestLabels {
                module: self.module.clone(),
                method,
                path,
                status_code: status,
            })
            .observe(elapsed_secs);
    }

    /// Increment the in-flight gauge as an attempt starts. Only [`Attempt`](crate::Attempt) moves
    /// the gauge, so it cannot be left unbalanced.
    pub(crate) fn inc_active(&self, method: MethodLabel, path: RouteLabel) {
        self.families
            .active_requests
            .get_or_create(&self.attempt_labels(method, path))
            .inc();
    }

    /// Decrement the in-flight gauge as an attempt finishes.
    pub(crate) fn dec_active(&self, method: MethodLabel, path: RouteLabel) {
        self.families
            .active_requests
            .get_or_create(&self.attempt_labels(method, path))
            .dec();
    }

    /// Count a retry (an attempt after the first for a logical request).
    pub fn inc_retry(&self, method: MethodLabel, path: RouteLabel) {
        self.families
            .retries
            .get_or_create(&self.attempt_labels(method, path))
            .inc();
    }

    fn attempt_labels(&self, method: MethodLabel, path: RouteLabel) -> AttemptLabels {
        AttemptLabels {
            module: self.module.clone(),
            method,
            path,
        }
    }
}

#[cfg(test)]
mod tests {
    use prometheus_client::registry::Registry;

    use super::*;

    fn encode(registry: &Registry) -> String {
        let mut out = String::new();
        prometheus_client::encoding::text::encode(&mut out, registry).unwrap();
        out
    }

    #[test]
    fn two_modules_share_one_registry() {
        let families = Families::default();
        let mut registry = Registry::default();
        families.register(&mut registry);
        families.module("a").record_request(
            MethodLabel::Get,
            RouteLabel("/x"),
            StatusLabel::Code(200),
            0.01,
        );
        families.module(String::from("b")).record_request(
            MethodLabel::Get,
            RouteLabel("/x"),
            StatusLabel::Error,
            0.02,
        );
        let out = encode(&registry);
        assert!(
            out.contains(
                r#"request_duration_seconds_count{module="a",method="GET",path="/x",status_code="200"} 1"#
            ),
            "{out}"
        );
        assert!(
            out.contains(
                r#"request_duration_seconds_count{module="b",method="GET",path="/x",status_code="error"} 1"#
            ),
            "{out}"
        );
    }

    #[test]
    fn retries_family_encodes_with_total_suffix() {
        let metrics = Families::default().module("m");
        metrics.inc_retry(MethodLabel::Get, RouteLabel("/r"));
        let mut registry = Registry::default();
        metrics.families().register(&mut registry);
        let out = encode(&registry);
        assert!(
            out.contains(r#"retries_total{module="m",method="GET",path="/r"} 1"#),
            "{out}"
        );
    }

    #[test]
    fn active_requests_go_up_and_down() {
        let metrics = Families::default().module("m");
        metrics.inc_active(MethodLabel::Post, RouteLabel("/a"));
        metrics.inc_active(MethodLabel::Post, RouteLabel("/a"));
        metrics.dec_active(MethodLabel::Post, RouteLabel("/a"));
        let mut registry = Registry::default();
        metrics.families().register(&mut registry);
        let out = encode(&registry);
        assert!(
            out.contains(r#"active_requests{module="m",method="POST",path="/a"} 1"#),
            "{out}"
        );
        assert_eq!(metrics.module(), "m");
    }
}
