//! Standard protocol clients for the miryad ecosystem.
//!
//! Each client has its own feature, off by default: `systemone`, `feeds`.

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
// encore `rhai` : les faces qui l'utilisent vivent dans ./feeds.rs, sous `feeds`. L'import
// `as _` marque volontairement la dépendance présente — sans lui, Cargo avertit
// « unused dependency `rhai` » (`cargo::unused_dependencies`, warn par défaut ; la batterie
// de ../tooling.sdd passe sans avertissement).
#[cfg(all(feature = "rhai", not(feature = "feeds")))]
use rhai as _;

/// Client of the System One decision API (`POST /v1/systemone`).
#[cfg(feature = "systemone")]
#[cfg_attr(docsrs, doc(cfg(feature = "systemone")))]
pub mod systemone;

/// RSS/Atom feed reading: stateless `feed_read`, cursor-based `feed_poll`, the async-first
/// `FeedClient` and their normalized `FeedEntry` / `FeedCursor` types (`src/feeds.sdd`).
#[cfg(feature = "feeds")]
#[cfg_attr(docsrs, doc(cfg(feature = "feeds")))]
pub mod feeds;

/// Global host identity required by the `feeds` client before any request: re-export of
/// `vynil_core::set_client_name` (`src/feeds.sdd`, « Identité de l'hôte », `lib.sdd`). The
/// crate never sets a name itself; without it, every real `feeds` request fails with
/// [`crate::feeds::FeedError::Other`] naming this function — the `feeds_mock` double is not
/// concerned.
#[cfg(feature = "feeds")]
#[cfg_attr(docsrs, doc(cfg(feature = "feeds")))]
pub use vynil_core::set_client_name;

/// Fixture-driven test double of the `feeds` module: the very script functions of
/// [`crate::feeds::feeds_module`] served from fixtures, no network and no `tokio`
/// (`src/feeds.sdd`, `feeds` + `rhai` only).
#[cfg(all(feature = "feeds", feature = "rhai"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "feeds", feature = "rhai"))))]
pub mod feeds_mock;
