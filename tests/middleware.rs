//! The adapter inside a reqwest-middleware stack: route label, unknown fallback, retries,
//! cancellation.

// Integration tests may unwrap; the crate-wide deny is for production code.
#![allow(clippy::unwrap_used)]
#![cfg(feature = "middleware")]

use std::time::Duration;

use prometheus_client::registry::Registry;
use reqwest_metered::{Families, Metrics, MetricsMiddleware, RouteLabel};
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware};
use reqwest_retry::{RetryTransientMiddleware, policies::ExponentialBackoff};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

fn metered_client(metrics: Metrics) -> ClientWithMiddleware {
    ClientBuilder::new(reqwest::Client::new())
        .with(MetricsMiddleware::new(metrics))
        .build()
}

fn encode(metrics: &Metrics) -> String {
    let mut registry = Registry::default();
    metrics.families().register(&mut registry);
    let mut out = String::new();
    prometheus_client::encoding::text::encode(&mut out, &registry).unwrap();
    out
}

/// A URL with a credential embedded in its path must never reach the exposition: the label
/// comes from the extension, the secret appears nowhere.
#[tokio::test]
async fn route_label_masks_secret_url_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/sekret123/endpoint"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let metrics = Families::default().module("test-client");
    let client = metered_client(metrics.clone());

    client
        .get(format!("{}/v2/sekret123/endpoint", server.uri()))
        .with_extension(RouteLabel("/v2/{key}/endpoint"))
        .send()
        .await
        .unwrap();

    let out = encode(&metrics);
    assert!(out.contains(r#"path="/v2/{key}/endpoint""#), "{out}");
    assert!(!out.contains("sekret123"), "{out}");
}

#[tokio::test]
async fn missing_route_label_falls_back_to_unknown() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/thing"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let metrics = Families::default().module("test-client");
    let client = metered_client(metrics.clone());

    client
        .get(format!("{}/thing", server.uri()))
        .send()
        .await
        .unwrap();

    let out = encode(&metrics);
    assert!(out.contains(r#"path="unknown""#), "{out}");
    assert!(!out.contains(r#"path="/thing""#), "{out}");
}

/// Inside the retry loop, every attempt is observed, retries are counted, and the in-flight
/// gauge ends at zero. The route label lives in the `Extensions` the retry middleware threads
/// through every attempt, so it holds across all of them.
#[tokio::test]
async fn records_each_attempt_status_and_retries() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/thing"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let policy = ExponentialBackoff::builder()
        .retry_bounds(Duration::from_millis(1), Duration::from_millis(5))
        .build_with_max_retries(2);
    let metrics = Families::default().module("test-client");
    let client = ClientBuilder::new(reqwest::Client::new())
        .with(RetryTransientMiddleware::new_with_policy(policy))
        .with(MetricsMiddleware::new(metrics.clone()))
        .build();

    let response = client
        .get(format!("{}/thing", server.uri()))
        .with_extension(RouteLabel("/thing"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 503);

    let out = encode(&metrics);
    assert!(
        out.contains(
            r#"request_duration_seconds_count{module="test-client",method="GET",path="/thing",status_code="503"} 3"#
        ),
        "{out}"
    );
    assert!(
        out.contains(r#"retries_total{module="test-client",method="GET",path="/thing"} 2"#),
        "{out}"
    );
    assert!(
        out.contains(r#"active_requests{module="test-client",method="GET",path="/thing"} 0"#),
        "{out}"
    );
}

/// A caller that gives up mid-flight drops the middleware future at its `next.run` await. The
/// gauge must still return to zero.
#[tokio::test]
async fn a_cancelled_request_still_releases_the_in_flight_gauge() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/slow"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let metrics = Families::default().module("test-client");
    let client = metered_client(metrics.clone());

    let elapsed = tokio::time::timeout(
        Duration::from_millis(50),
        client
            .get(format!("{}/slow", server.uri()))
            .with_extension(RouteLabel("/slow"))
            .send(),
    )
    .await;
    assert!(
        elapsed.is_err(),
        "the request must still be in flight when dropped"
    );

    let out = encode(&metrics);
    assert!(
        out.contains(r#"active_requests{module="test-client",method="GET",path="/slow"} 0"#),
        "{out}"
    );
}
