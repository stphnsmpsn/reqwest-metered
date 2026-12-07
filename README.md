# reqwest-metered

Per-attempt Prometheus metrics for [reqwest](https://crates.io/crates/reqwest) clients.

Every HTTP attempt is recorded with its method, a low-cardinality route label and its status
code, or `error` when no response arrived. Retries are counted, in-flight requests are gauged,
and a cancelled request releases its in-flight count on drop instead of leaking it.

## Series

All three families share the labels `module` (which client), `method` (the OpenTelemetry
well-known set, anything else `_OTHER`) and `path` (the `RouteLabel` you attach, never the URL).

| Family                     | Type      | Extra labels                              |
|----------------------------|-----------|-------------------------------------------|
| `request_duration_seconds` | histogram | `status_code`: the numeric code or `error` |
| `active_requests`          | gauge     |                                           |
| `retries_total`            | counter   |                                           |

## Registering

A family may only be registered once per registry, so a process with several clients creates one
`Families`, registers it once, and gives each client its own `Metrics` handle with a distinct
`module` value. The module may be a `&'static str` or an owned `String`.

```rust
use prometheus_client::registry::Registry;
use reqwest_metered::Families;

let families = Families::default();
let search = families.module("search");
let billing = families.module(format!("tenant/{}", "acme"));

let mut registry = Registry::default();
families.register(&mut registry);
// Or namespaced: families.register(registry.sub_registry_with_prefix("http_client"));
```

`Metrics::new("name")` is the single-client shortcut: it creates its own `Families`, reachable
through `metrics.families()` for registration.

## Raw reqwest

```rust,no_run
use reqwest_metered::{Attempt, MethodLabel, Metrics, RouteLabel};

async fn search(client: &reqwest::Client, metrics: &Metrics) -> reqwest::Result<reqwest::Response> {
    let attempt = Attempt::begin(metrics, MethodLabel::Get, RouteLabel("searchItems"));
    let result = client.get("https://api.example.com/search").send().await;
    attempt.finish(&result);
    result
}
```

The guard increments `active_requests` on `begin`, observes the duration and status on
`finish`, and decrements on drop whether or not `finish` ran.

## reqwest-middleware

With the default `middleware` feature:

```rust,no_run
use reqwest_metered::{Metrics, MetricsMiddleware, RouteLabel};
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware};
use reqwest_retry::{RetryTransientMiddleware, policies::ExponentialBackoff};

fn client(metrics: Metrics) -> ClientWithMiddleware {
    let retry = ExponentialBackoff::builder().build_with_max_retries(3);
    ClientBuilder::new(reqwest::Client::new())
        .with(RetryTransientMiddleware::new_with_policy(retry)) // outer: retries
        .with(MetricsMiddleware::new(metrics)) // inner: sees every attempt
        .build()
}

async fn search(client: &ClientWithMiddleware) -> reqwest_middleware::Result<reqwest::Response> {
    client
        .get("https://api.example.com/search")
        .with_extension(RouteLabel("searchItems"))
        .send()
        .await
}
```

Put the metrics middleware *inside* the retry middleware so each attempt is observed with its
real status and retries are counted. A request without a `RouteLabel` is recorded as
`path="unknown"`.

## Lineage

The metrics families and the middleware adapter derive from Apyx's `apyx-reqwest-middleware`
(Apache-2.0); the recording guard is new.

## License

Apache-2.0.
