//! Per-attempt Prometheus metrics for reqwest clients.
//!
//! [`Metrics`] is a recording handle onto a shared set of [`Families`]. [`Attempt`] records one
//! HTTP attempt through it and releases the in-flight count when dropped. With the `middleware`
//! feature, [`MetricsMiddleware`] does the same inside a `reqwest-middleware` stack.
#![forbid(unsafe_code)]

mod attempt;
mod metrics;
#[cfg(feature = "middleware")]
mod middleware;

pub use attempt::{Attempt, RouteLabel, UNKNOWN_ROUTE, method_label};
pub use metrics::{Families, Metrics, StatusLabel};
#[cfg(feature = "middleware")]
pub use middleware::MetricsMiddleware;
