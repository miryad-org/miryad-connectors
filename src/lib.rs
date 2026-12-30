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
// encore `rhai` : les faces qui l'utilisent vivent dans ./feeds/mod.rs et ./observability/,
// sous leurs features. L'import `as _` marque volontairement la dépendance présente —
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
/// `FeedClient` and their normalized `FeedEntry` / `FeedCursor` types (`src/feeds/mod.sdd`).
#[cfg(feature = "feeds")]
#[cfg_attr(docsrs, doc(cfg(feature = "feeds")))]
pub mod feeds;

/// Observability clients (`src/observability/mod.sdd`), re-exported flat at the crate root.
#[cfg(feature = "query_client")]
mod observability;

#[cfg(feature = "query_client")]
#[cfg_attr(docsrs, doc(cfg(feature = "query_client")))]
pub use observability::query_client;

#[cfg(feature = "prometheus")]
#[cfg_attr(docsrs, doc(cfg(feature = "prometheus")))]
pub use observability::prometheus;

#[cfg(all(feature = "prometheus", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "prometheus", feature = "rhai"))))]
pub use observability::prometheus_mock;

#[cfg(feature = "loki")]
#[cfg_attr(docsrs, doc(cfg(feature = "loki")))]
pub use observability::loki;

#[cfg(all(feature = "loki", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "loki", feature = "rhai"))))]
pub use observability::loki_mock;

/// Global host identity required by the `feeds` and `query_client` clients before any request:
/// re-export of `vynil_core::set_client_name` (`src/feeds/mod.sdd`, `src/observability/query_client.sdd`,
/// « Identité de l'hôte », `lib.sdd`). The crate never sets a name itself; without it, every
/// real request fails with a typed `Other` error naming this function — the `feeds_mock` double
/// is not concerned.
#[cfg(any(feature = "feeds", feature = "query_client"))]
#[cfg_attr(docsrs, doc(cfg(any(feature = "feeds", feature = "query_client"))))]
pub use vynil_core::set_client_name;

/// Fixture-driven test double of the `feeds` module: the very script functions of
/// [`crate::feeds::feeds_module`] served from fixtures, no network and no `tokio`
/// (`src/feeds/mod.sdd`, `feeds` + `rhai` only).
#[cfg(all(feature = "feeds", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "feeds", feature = "rhai"))))]
#[path = "feeds/mock.rs"]
pub mod feeds_mock;
