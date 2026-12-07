# reqwest-metered

Per-attempt Prometheus metrics for [reqwest](https://crates.io/crates/reqwest) clients.

Every HTTP attempt is recorded with its method, a low-cardinality route label and its status
code, or `error` when no response arrived. Retries are counted, in-flight requests are gauged,
and a cancelled request releases its in-flight count on drop instead of leaking it.

## Series

All three families share the labels `module` (which client), `method` (the OpenTelemetry
well-known set, anything else `_OTHER`) and `path` (the route label you attach, never the URL).

| Family | Type | Extra labels |
|---|---|---|
| `request_duration_seconds` | histogram | `status_code`: the numeric code or `error` |
| `active_requests` | gauge | |
| `retries_total` | counter | |

Register one `Families` per process and hand each client a `Metrics` handle with its own
`module` value. Families may only be registered once per registry.

## Raw reqwest

```rust
use reqwest_metered::{Attempt, MethodLabel, Metrics};

let metrics = Metrics::new("search");
let attempt = Attempt::begin(&metrics, MethodLabel::Get, "searchItems");
let result = client.get(url).send().await;
attempt.finish(&result);
```

The guard increments `active_requests` on `begin`, observes the duration and status on
`finish`, and decrements on drop whether or not `finish` ran.

## reqwest-middleware

With the default `middleware` feature:

```rust
use reqwest_metered::{MetricsMiddleware, Metrics, RouteLabel};
use reqwest_middleware::ClientBuilder;

let client = ClientBuilder::new(reqwest::Client::new())
    .with(retry_middleware)                       // outer: retries
    .with(MetricsMiddleware::new(Metrics::new("search")))  // inner: sees every attempt
    .build();

client.get(url).with_extension(RouteLabel("searchItems")).send().await?;
```

Put the metrics middleware *inside* the retry middleware so each attempt is observed with its
real status and retries are counted. A request without a `RouteLabel` is recorded as
`path="unknown"`.

## Lineage

The metrics families and the middleware adapter derive from Apyx's `apyx-reqwest-middleware`
(Apache-2.0); the recording guard is new.

## License

Apache-2.0.
