//! The guard against a real reqwest client: status, transport error, drop, method labels.

// Integration tests may unwrap; the crate-wide deny is for production code.
#![allow(clippy::unwrap_used)]

use prometheus_client::registry::Registry;
use reqwest_metered::{Attempt, MethodLabel, Metrics};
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
    let metrics = Metrics::new("raw");
    let client = reqwest::Client::new();

    let attempt = Attempt::begin(&metrics, MethodLabel::Get, "getThing");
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
    let metrics = Metrics::new("raw");
    let attempt = Attempt::begin(&metrics, MethodLabel::Get, "r");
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
    let metrics = Metrics::new("raw");
    {
        let _attempt = Attempt::begin(&metrics, MethodLabel::Get, "r");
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
