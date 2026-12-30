//! Standard protocol clients for the miryad ecosystem.
//!
//! Each client has its own feature, off by default: `systemone`, `feeds`, `prometheus`, `loki`,
//! `query_client` (the shared read kernel of the `prometheus` and `loki` connectors).

#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        clippy::unwrap_in_result,
        clippy::panic_in_result_fn
    )
)]

// Sous `rhai` seul (ou `metadata` seule, qui l'implique), aucun code de la crate ne référence
// encore `rhai` : les faces qui l'utilisent vivent dans ./feeds.rs, ./prometheus.rs et
// ./loki.rs, sous leurs features. L'import `as _` marque volontairement la dépendance présente —
// sans lui, Cargo avertit « unused dependency » (`cargo::unused_dependencies`, warn par défaut ;
// la batterie de ../tooling.sdd passe sans avertissement). `chrono` suit la même feature `rhai`
// (`dep:chrono`) : même motif, même porte.
#[cfg(all(
    feature = "rhai",
    not(feature = "feeds"),
    not(feature = "prometheus"),
    not(feature = "loki")
))]
use {chrono as _, rhai as _};

/// Aides privées communes aux faces Rhai des clients (`src/script.sdd`) : métadonnées
/// d'inscription, type de résultat de script et conversions d'erreur. Jamais ré-exportées —
/// sous `rhai` ET au moins un client (aujourd'hui `feeds`, `prometheus` et `loki`).
#[cfg(all(
    feature = "rhai",
    any(feature = "feeds", feature = "prometheus", feature = "loki")
))]
mod script;

/// Client of the System One decision API (`POST /v1/systemone`).
#[cfg(feature = "systemone")]
#[cfg_attr(docsrs, doc(cfg(feature = "systemone")))]
pub mod systemone;

/// RSS/Atom feed reading: stateless `feed_read`, cursor-based `feed_poll`, the async-first
/// `FeedClient` and their normalized `FeedEntry` / `FeedCursor` types (`src/feeds.sdd`).
#[cfg(feature = "feeds")]
#[cfg_attr(docsrs, doc(cfg(feature = "feeds")))]
pub mod feeds;

/// Shared read kernel of the Prometheus and Loki protocol clients: the host-configured
/// `QueryClient`, bounded streaming reads and the typed `QueryError` (`src/query_client.sdd`).
/// A SHARED kernel, not an internal one (decision 2026-11-20 « Rust first »): its types are
/// public; the `prometheus` and `loki` features imply this one.
#[cfg(feature = "query_client")]
#[cfg_attr(docsrs, doc(cfg(feature = "query_client")))]
pub mod query_client;

/// Read connector for Prometheus-compatible APIs (Prometheus, Mimir, Thanos, VictoriaMetrics)
/// over the shared [`crate::query_client`] kernel: the async-first [`crate::prometheus::PrometheusClient`],
/// the normalized [`crate::prometheus::SeriesResult`] and — under `rhai` too — the host module
/// [`crate::prometheus::prometheus_module`] the host registers under the name it chooses
/// (`src/prometheus.sdd`).
#[cfg(feature = "prometheus")]
#[cfg_attr(docsrs, doc(cfg(feature = "prometheus")))]
pub mod prometheus;

/// Fixture-driven test double of the `prometheus` host module: the very script functions of
/// [`crate::prometheus::prometheus_module`] served from fixtures, no network and no `tokio`
/// (`src/prometheus.sdd`, `prometheus` + `rhai` only).
#[cfg(all(feature = "prometheus", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "prometheus", feature = "rhai"))))]
pub mod prometheus_mock;

/// Read connector for Loki over the shared [`crate::query_client`] kernel: the async-first
/// [`crate::loki::LokiClient`], the normalized [`crate::loki::LogsResult`] and — under `rhai`
/// too — the host module [`crate::loki::loki_module`] the host registers under the name it
/// chooses (`src/loki.sdd`).
#[cfg(feature = "loki")]
#[cfg_attr(docsrs, doc(cfg(feature = "loki")))]
pub mod loki;

/// Fixture-driven test double of the `loki` host module: the very script function of
/// [`crate::loki::loki_module`] served from fixtures, no network and no `tokio`
/// (`src/loki.sdd`, `loki` + `rhai` only).
#[cfg(all(feature = "loki", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "loki", feature = "rhai"))))]
pub mod loki_mock;

/// Global host identity required by the `feeds` and `query_client` clients before any request:
/// re-export of `vynil_core::set_client_name` (`src/feeds.sdd`, `src/query_client.sdd`,
/// « Identité de l'hôte », `lib.sdd`). The crate never sets a name itself; without it, every
/// real request fails with a typed `Other` error naming this function — the `feeds_mock` double
/// is not concerned.
#[cfg(any(feature = "feeds", feature = "query_client"))]
#[cfg_attr(docsrs, doc(cfg(any(feature = "feeds", feature = "query_client"))))]
pub use vynil_core::set_client_name;

/// Fixture-driven test double of the `feeds` module: the very script functions of
/// [`crate::feeds::feeds_module`] served from fixtures, no network and no `tokio`
/// (`src/feeds.sdd`, `feeds` + `rhai` only).
#[cfg(all(feature = "feeds", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "feeds", feature = "rhai"))))]
pub mod feeds_mock;
