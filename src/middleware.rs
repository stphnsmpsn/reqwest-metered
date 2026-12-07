// Derived from apyx-labs/toolkit (crates/apyx-reqwest-middleware), Apache-2.0. Modified.

//! The [`reqwest_middleware`] adapter: one [`Attempt`] per `handle` call.

use http::Extensions;
use reqwest::{Request, Response};
use reqwest_middleware::{Middleware, Next, Result};

use crate::{Attempt, MethodLabel, Metrics, RouteLabel, UNKNOWN_ROUTE};

/// Per-request attempt counter, stored in the request [`Extensions`] so it survives across
/// retries (`reqwest-retry` threads the same `Extensions` through every attempt). Assumes a
/// fresh `Extensions` per logical request: a reused one would count the next request's first
/// attempt as a retry.
#[derive(Clone, Copy)]
struct AttemptCount(u32);

/// Records HTTP client metrics for every individual request attempt.
///
/// Register it *inside* the retry middleware so it observes each attempt with its real method,
/// route label and status, which is what lets it count retries and intermediate statuses.
#[derive(Debug)]
pub struct MetricsMiddleware {
    metrics: Metrics,
}

impl MetricsMiddleware {
    pub fn new(metrics: Metrics) -> Self {
        Self { metrics }
    }
}

#[async_trait::async_trait]
impl Middleware for MetricsMiddleware {
    async fn handle(&self, req: Request, ext: &mut Extensions, next: Next<'_>) -> Result<Response> {
        let method = MethodLabel::from(req.method());
        let route = ext.get::<RouteLabel>().map_or(UNKNOWN_ROUTE, |r| r.0);

        // Any attempt beyond the first is a retry.
        let attempt = ext.get::<AttemptCount>().map_or(0, |c| c.0);
        if attempt > 0 {
            self.metrics.inc_retry(method, route);
        }
        ext.insert(AttemptCount(attempt.saturating_add(1)));

        let guard = Attempt::begin(&self.metrics, method, route);
        let result = next.run(req, ext).await;
        guard.finish(&result);
        result
    }
}
