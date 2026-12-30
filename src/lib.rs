//! Standard protocol clients for the miryad ecosystem.
//!
//! Each client has its own feature, off by default: `systemone`, `feeds`, `prometheus`, `loki`,
//! `stablediffusion`, `query_client` (the shared read kernel of the `prometheus` and `loki`
//! connectors).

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
// encore `rhai`, `chrono` ni `vynil-core` : les faces qui les utilisent vivent dans
// ./systemone/module.rs, ./stablediffusion/module.rs, ./feeds/mod.rs et ./observability/, sous
// leurs features. Les imports `as _` marquent volontairement les dépendances présentes — sans
// eux, Cargo avertit « unused dependency » (`cargo::unused_dependencies`, warn par défaut ; la
// batterie de ../tooling.sdd passe sans avertissement). `chrono` suit la feature `rhai`
// (`dep:chrono`) : même motif, même porte. `vynil-core` suit la feature `rhai` depuis
// `src/systemone/module.sdd` (`dep:vynil-core`, features `rhai` et `rt`) : même motif, même
// porte.
#[cfg(all(
    feature = "rhai",
    not(feature = "feeds"),
    not(feature = "prometheus"),
    not(feature = "loki")
))]
use {chrono as _, rhai as _, vynil_core as _};

/// Aides privées communes aux faces Rhai des clients (`src/script.sdd`) : métadonnées
/// d'inscription, type de résultat de script et conversions d'erreur. Jamais ré-exportées —
/// sous `rhai` ET au moins un client (aujourd'hui `systemone`, `stablediffusion`, `feeds`,
/// `prometheus` et `loki`).
#[cfg(all(
    feature = "rhai",
    any(
        feature = "systemone",
        feature = "stablediffusion",
        feature = "feeds",
        feature = "prometheus",
        feature = "loki"
    )
))]
mod script;

/// Forme affichable d'une URL d'hôte sans secret (`src/redact.sdd`) : rend une `base_url` pour
/// un `Debug` ou une trace. Privée, jamais ré-exportée. Partagée par `systemone` et
/// `stablediffusion`.
#[cfg(any(feature = "systemone", feature = "stablediffusion"))]
mod redact;

/// Client of the System One decision API (`POST /v1/systemone`).
#[cfg(feature = "systemone")]
#[cfg_attr(docsrs, doc(cfg(feature = "systemone")))]
pub mod systemone;

/// Client of the OpenAI-compatible image routes (`sd-server`), behind the `stablediffusion`
/// feature (`src/stablediffusion/mod.sdd`).
#[cfg(feature = "stablediffusion")]
#[cfg_attr(docsrs, doc(cfg(feature = "stablediffusion")))]
pub mod stablediffusion;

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

#[cfg(feature = "loki")]
#[cfg_attr(docsrs, doc(cfg(feature = "loki")))]
pub use observability::loki;

/// Global host identity required by the `feeds` and `query_client` clients before any request:
/// re-export of `vynil_core::set_client_name` (`src/feeds/mod.sdd`, `src/observability/query_client.sdd`,
/// « Identité de l'hôte », `lib.sdd`). The crate never sets a name itself; without it, every
/// real request fails with a typed `Other` error naming this function.
#[cfg(any(feature = "feeds", feature = "query_client"))]
#[cfg_attr(docsrs, doc(cfg(any(feature = "feeds", feature = "query_client"))))]
pub use vynil_core::set_client_name;
