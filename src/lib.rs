//! Per-attempt Prometheus metrics for reqwest clients.
//!
//! [`Metrics`] is a recording handle onto a shared set of [`Families`]. [`Attempt`] records one
//! HTTP attempt through it and releases the in-flight count when dropped. With the `middleware`
//! feature, [`MetricsMiddleware`] does the same inside a `reqwest-middleware` stack.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod attempt;
mod metrics;
#[cfg(feature = "middleware")]
mod middleware;

pub use attempt::{Attempt, RouteLabel};
pub use metrics::{Families, MethodLabel, Metrics, StatusLabel};
#[cfg(feature = "middleware")]
pub use middleware::MetricsMiddleware;

/// The README's examples are compiled as doctests so they cannot drift from the API.
#[cfg(all(doctest, feature = "middleware"))]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
