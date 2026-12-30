//! Observability read clients: the shared `query_client` kernel and the `prometheus` and `loki`
//! connectors (`mod.sdd`). The crate root re-exports each of them: this module is not public.

/// Shared read kernel of the Prometheus and Loki protocol clients: the host-configured
/// `QueryClient`, bounded streaming reads and the typed `QueryError` (`src/observability/query_client.sdd`).
/// A SHARED kernel, not an internal one (decision 2026-11-20 « Rust first »): its types are
/// public; the `prometheus` and `loki` features imply this one.
#[cfg(feature = "query_client")]
#[cfg_attr(docsrs, doc(cfg(feature = "query_client")))]
pub mod query_client;

/// Read connector for Prometheus-compatible APIs (Prometheus, Mimir, Thanos, VictoriaMetrics)
/// over the shared [`crate::query_client`] kernel: the async-first [`crate::prometheus::PrometheusClient`],
/// the normalized [`crate::prometheus::SeriesResult`] and — under `rhai` too — the host module
/// [`crate::prometheus::prometheus_module`] the host registers under the name it chooses
/// (`src/observability/prometheus.sdd`).
#[cfg(feature = "prometheus")]
#[cfg_attr(docsrs, doc(cfg(feature = "prometheus")))]
pub mod prometheus;

/// Fixture-driven test double of the `prometheus` host module: the very script functions of
/// [`crate::prometheus::prometheus_module`] served from fixtures, no network and no `tokio`
/// (`src/observability/prometheus.sdd`, `prometheus` + `rhai` only).
#[cfg(all(feature = "prometheus", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "prometheus", feature = "rhai"))))]
pub mod prometheus_mock;

/// Read connector for Loki over the shared [`crate::query_client`] kernel: the async-first
/// [`crate::loki::LokiClient`], the normalized [`crate::loki::LogsResult`] and — under `rhai`
/// too — the host module [`crate::loki::loki_module`] the host registers under the name it
/// chooses (`src/observability/loki.sdd`).
#[cfg(feature = "loki")]
#[cfg_attr(docsrs, doc(cfg(feature = "loki")))]
pub mod loki;

/// Fixture-driven test double of the `loki` host module: the very script function of
/// [`crate::loki::loki_module`] served from fixtures, no network and no `tokio`
/// (`src/observability/loki.sdd`, `loki` + `rhai` only).
#[cfg(all(feature = "loki", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "loki", feature = "rhai"))))]
pub mod loki_mock;
