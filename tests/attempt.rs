//! The guard against a real reqwest client: status, transport error, drop, method labels.

// Integration tests may unwrap; the crate-wide deny is for production code.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use prometheus_client::registry::Registry;
use reqwest_metered::{Attempt, Families, MethodLabel, Metrics, RouteLabel};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

fn encode(metrics: &Metrics) -> String {
    let mut registry = Registry::default();
    metrics.families().register(&mut registry);
    let mut out = String::new();
    prometheus_client::encoding::text::encode(&mut out, &registry).unwrap();
    out
}

#[tokio::test]
async fn a_response_is_recorded_with_its_status_and_the_gauge_returns_to_zero() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/thing"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let metrics = Families::default().module("raw");
    let client = reqwest::Client::new();

    let attempt = Attempt::begin(&metrics, MethodLabel::Get, RouteLabel("getThing"));
    let result = client.get(format!("{}/thing", server.uri())).send().await;
    attempt.finish(&result);

    let out = encode(&metrics);
    assert!(
        out.contains(
            r#"request_duration_seconds_count{module="raw",method="GET",path="getThing",status_code="503"} 1"#
        ),
        "{out}"
    );
    assert!(
        out.contains(r#"active_requests{module="raw",method="GET",path="getThing"} 0"#),
        "{out}"
    );
}

#[tokio::test]
async fn a_transport_error_is_recorded_as_error() {
    let metrics = Families::default().module("raw");
    let attempt = Attempt::begin(&metrics, MethodLabel::Get, RouteLabel("r"));
    let result = reqwest::Client::new()
        .get("http://127.0.0.1:9/x")
        .send()
        .await;
    assert!(result.is_err(), "port 9 must refuse");
    attempt.finish(&result);

    let out = encode(&metrics);
    assert!(
        out.contains(r#"request_duration_seconds_count{module="raw",method="GET",path="r",status_code="error"} 1"#),
        "{out}"
    );
    assert!(
        out.contains(r#"active_requests{module="raw",method="GET",path="r"} 0"#),
        "{out}"
    );
}

#[tokio::test]
async fn a_dropped_guard_releases_the_gauge_and_observes_nothing() {
    let metrics = Families::default().module("raw");
    {
        let _attempt = Attempt::begin(&metrics, MethodLabel::Get, RouteLabel("r"));
        let out = encode(&metrics);
        assert!(
            out.contains(r#"active_requests{module="raw",method="GET",path="r"} 1"#),
            "{out}"
        );
    }
    let out = encode(&metrics);
    assert!(
        out.contains(r#"active_requests{module="raw",method="GET",path="r"} 0"#),
        "{out}"
    );
    assert!(!out.contains("request_duration_seconds_count{"), "{out}");
}

#[test]
fn method_label_is_the_well_known_set_or_other() {
    assert_eq!(MethodLabel::from(&reqwest::Method::GET), MethodLabel::Get);
    assert_eq!(MethodLabel::from(&reqwest::Method::PATCH).as_str(), "PATCH");
    assert_eq!(
        MethodLabel::from(&reqwest::Method::from_bytes(b"PURGE").unwrap()),
        MethodLabel::Other
    );
    assert_eq!(MethodLabel::Other.as_str(), "_OTHER");
}

#[test]
fn the_unknown_route_is_a_route_label() {
    assert_eq!(RouteLabel::UNKNOWN.0, "unknown");
}

/// A caller that gives up at the `.await` drops the guard mid-flight. The gauge must still
/// return to zero, with no middleware stack involved.
#[tokio::test]
async fn a_cancelled_raw_request_still_releases_the_gauge() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/slow"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let metrics = Families::default().module("raw");
    let client = reqwest::Client::new();

    let elapsed = tokio::time::timeout(Duration::from_millis(50), async {
        let attempt = Attempt::begin(&metrics, MethodLabel::Get, RouteLabel("slow"));
        let result = client.get(format!("{}/slow", server.uri())).send().await;
        attempt.finish(&result);
    })
    .await;
    assert!(
        elapsed.is_err(),
        "the request must still be in flight when dropped"
    );

    let out = encode(&metrics);
    assert!(
        out.contains(r#"active_requests{module="raw",method="GET",path="slow"} 0"#),
        "{out}"
    );
    assert!(!out.contains("request_duration_seconds_count{"), "{out}");
}
