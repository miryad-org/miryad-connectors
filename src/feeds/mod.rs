//! RSS/Atom feed reading for Rhai (issue vynil-org/vynil-core#56, `mod.sdd`).
//!
//! Two levels of API over one kernel — fetch through the guarded [`Fetcher`] (the module's
//! sole egress: a [`FeedsNetPolicy`] judges every resolved address at every hop), parse
//! through `feed-rs`, normalize into [`crate::feeds::FeedEntry`]: [`crate::feeds::feed_read`] is
//! stateless (the whole stream is downloaded every call), [`crate::feeds::feed_poll`] carries an
//! opaque, versioned [`crate::feeds::FeedCursor`] the caller persists as-is, with conditional
//! fetch (`ETag`, `Last-Modified`) and new-entry detection by guid. The module knows nothing of
//! the caller's data
//! model: no cache, no storage, no module state — everything lives in the cursor, which is a
//! transport OPTIMIZATION, not a guarantee (a lost cursor costs a re-download, never a loss).
//!
//! Entries of any supported syntax (Atom, RSS 0.9x–2.0, JSON Feed) normalize to the same seven
//! fields, same types. Dates are `i64` MILLISECONDS since the UTC epoch (`()` script-side, `None`
//! Rust-side when absent — never an invented date). The synchronous entry points (`feed_read`,
//! `feed_poll`, the Rhai faces) bridge their fetch once through `vynil_core::rt::block_on`; the
//! async-first [`crate::feeds::FeedClient`] awaits the same fetch with no bridge. Either way no
//! tokio panic reaches the host. Errors arrive typed, never as a panic: an invalid feed is
//! [`FeedError::Invalid`] (`FEED-001`), a bad cursor is [`FeedError::Cursor`] (`FEED-002`),
//! and every failure of the guarded fetch — refused address, resolution, redirect, status,
//! size, timeout, transport — is [`FeedError::Unavailable`], the single fixed
//! `MRD-FEEDS-002` message of the guard (décision 2027-01-02, « Erreur réseau unique »).
//!
//! Nothing is auto-wired into `Script::new_bare` — the network is never auto-wired
//! (`mod.sdd`, `engine.sdd`); call `crate::feeds::feeds_rhai_register` or register
//! `crate::feeds::feeds_module` (issue #78: the Rust core — [`crate::feeds::FeedClient`],
//! [`crate::feeds::feed_read`], [`crate::feeds::feed_poll`] — stands under `feeds` alone, the
//! Rhai face needs `feeds` AND `rhai`).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::RwLock;

use feed_rs::{model::Entry as RsEntry, parser};
#[cfg(feature = "rhai")]
use rhai::{
    Array, Dynamic, Engine, FnNamespace, FuncRegistration, ImmutableString, Map, Module, RhaiNativeFunc,
    Variant,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tracing::warn;

#[cfg(feature = "rhai")]
use vynil_core::chrono::DateTimeHandler;

use crate::feeds::policy::normalize_url;

// ── Garde réseau et analyse assainies (portées depuis miryad-core 0.15.0, `src/feeds/*.sdd`) ──
// Modules privés : leur surface publique est ré-exportée à la racine du module `feeds`
// (`src/feeds/policy.sdd`, `src/feeds/fetch.sdd`, `src/feeds/parse.sdd`, `Must` 0.2.0 : « Les
// éléments deviennent publics sous `miryad_connectors::feeds` »).
mod fetch;
#[cfg(feature = "feeds-sanitize")]
mod parse;
mod policy;

pub use fetch::{FetchOutcome, Fetcher, Resolver, SystemResolver, Validators};
#[cfg(feature = "feeds-sanitize")]
#[cfg_attr(docsrs, doc(cfg(feature = "feeds-sanitize")))]
pub use parse::{ParsedEntry, ParsedFeed, parse_feed};
pub use policy::{FeedsNetPolicy, IpNet};

// Aides communes aux faces Rhai des clients (`src/script.sdd`) : `documented`, `RhaiRes`,
// `rhai_err`, `rhai_err_str`. `Target` et `register_free_at` restent ici.
#[cfg(feature = "rhai")]
use crate::script::{RhaiRes, documented, rhai_err, rhai_err_str};

/// Sole cursor version understood by [`FeedCursor::from_map`] (a cursor carrying any other `v`
/// is refused in [`FeedError::Cursor`], never by a panic).
const CURSOR_VERSION: i64 = 1;

/// Errors returned by the `feeds` module (`src/feeds/mod.sdd`, section « Erreurs »). `Debug` +
/// `thiserror::Error`, never a panic. The `Display` texts of [`FeedError::Invalid`] and
/// [`FeedError::Cursor`] carry the stable searchable codes `FEED-001` / `FEED-002`, frozen in
/// the format strings — part of the API contract, exposed with no constant.
#[derive(Debug, thiserror::Error)]
pub enum FeedError {
    /// An invalid feed, or a response that is not a feed at all, an unreadable URL or one
    /// without a host.
    #[error("FEED-001 invalid feed: {0}")]
    Invalid(String),

    /// A feed cursor of unknown version, or carrying a field of the wrong type.
    #[error("FEED-002 invalid feed cursor: {0}")]
    Cursor(String),

    /// Any failure of the guarded fetch — refused address, resolution, redirect, status,
    /// size, timeout, transport (`mod.sdd`, décision 2027-01-02 « Erreur réseau unique ») :
    /// exactly the fixed message of [`FeedsError::FeedUnavailable`], never an URL, an
    /// address, a status or a body (DSD `miryad-connectors` `NFR-3`).
    #[error("{}", FeedsError::FeedUnavailable)]
    Unavailable,

    /// The `vynil-core` cancellation token of the calling thread was cancelled during a
    /// synchronous call: `rt::block_on` refused the fetch (before or during), the operation is
    /// abandoned, never half-done (`src/feeds/mod.sdd` « Erreurs »). Its `Display` carries the
    /// stable code `CANCEL-001`, like `FEED-001` / `FEED-002`.
    #[error("CANCEL-001 operation cancelled")]
    Cancelled,

    /// Catch-all: refused tokio bridge, other `vynil-core` error.
    #[error("Error: {0}")]
    Other(String),
}

/// Result of a `feeds` operation: errors carry as [`FeedError`].
type Result<T> = std::result::Result<T, FeedError>;

/// Conversion d'un échec de la garde réseau ou de l'analyse portés (`src/feeds/policy.sdd`,
/// `src/feeds/fetch.sdd`, `src/feeds/parse.sdd`) : « Erreur réseau unique » (décision
/// 2027-01-02, `mod.sdd`) — tout échec du récupérateur devient [`FeedError::Unavailable`],
/// au message fixe de [`FeedsError::FeedUnavailable`]. Une URL illisible reste
/// [`FeedError::Invalid`] (« URL illisible ou sans hôte », `mod.sdd` « Erreurs ») ; une
/// variable d'environnement illisible porte en [`FeedError::Other`] son code stable et le
/// NOM de la variable fautive, jamais sa valeur.
impl From<FeedsError> for FeedError {
    fn from(err: FeedsError) -> Self {
        match err {
            FeedsError::InvalidUrl => Self::Invalid(err.message()),
            FeedsError::FeedUnavailable => Self::Unavailable,
            FeedsError::InvalidConfig(_) => Self::Other(err.to_string()),
        }
    }
}

impl From<vynil_core::Error> for FeedError {
    fn from(err: vynil_core::Error) -> Self {
        match err {
            // Le récupérateur gardé ne laisse jamais passer une erreur `reqwest` (elle devient
            // `FeedUnavailable` dans `./fetch.rs`) et le pont `rt::block_on` n'en produit
            // plus : armée défensive. Son `Display` porterait l'URL (« Sans URL dans les
            // erreurs ») : jamais rendu — la famille réseau unique l'emporte.
            vynil_core::Error::ReqwestError(_) => Self::Unavailable,
            // Le pont tokio refusé (`rt::block_on` sur un runtime `current_thread`) porte son
            // message en `Other` : le porter tel quel, sans double préfixe `Error:`.
            vynil_core::Error::Other(s) => Self::Other(s),
            // Annulation par le jeton de `vynil-core` (`rt::block_on` sous `cancel::scope`) :
            // portée typée, jamais dans `Other` (`src/feeds/mod.sdd`, Scenario « une annulation
            // reste typée »).
            vynil_core::Error::Cancelled => Self::Cancelled,
            other => Self::Other(other.to_string()),
        }
    }
}

/// Erreur interne de la garde réseau et de l'analyse portées depuis miryad-core
/// (`src/feeds/policy.sdd`, `src/feeds/fetch.sdd`, `src/feeds/parse.sdd`, `Raises`) : un code
/// `MRD-FEEDS-NNN` par cas, un message **fixe et borné** — jamais une URL, une adresse, un
/// statut HTTP, un corps ni une valeur fournie par un appelant. Seules les variantes que le
/// portage emploie vivent ici ; les fonctions publiques du module (`feed_read`, `feed_poll`,
/// [`FeedClient`]) porteront leurs échecs en [`FeedError`], aux mêmes messages fixes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedsError {
    /// `MRD-FEEDS-001` — URL refusée avant toute requête : syntaxe, schéma, identifiants,
    /// longueur.
    InvalidUrl,
    /// `MRD-FEEDS-002` — toute récupération ou analyse en échec, adresse refusée comprise :
    /// une seule erreur générique, pour que les échecs ne se distinguent pas.
    FeedUnavailable,
    /// `MRD-FEEDS-004` — garde réseau, bornes ou variable d'environnement invalides. Porte le
    /// **nom** de la règle ou de la variable fautive, jamais sa valeur.
    InvalidConfig(&'static str),
}

impl FeedsError {
    /// Code stable `MRD-FEEDS-NNN` de la variante.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidUrl => "MRD-FEEDS-001",
            Self::FeedUnavailable => "MRD-FEEDS-002",
            Self::InvalidConfig(_) => "MRD-FEEDS-004",
        }
    }

    /// Message fixe de la variante ; `InvalidConfig` nomme la règle ou la variable fautive,
    /// jamais sa valeur.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::InvalidUrl => "invalid feed URL".to_string(),
            Self::FeedUnavailable => "feed unavailable".to_string(),
            Self::InvalidConfig(name) => format!("invalid feeds configuration: {name}"),
        }
    }
}

impl std::fmt::Display for FeedsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code(), self.message())
    }
}

impl std::error::Error for FeedsError {}

/// Politique réseau posée par l'hôte pour tout le module (`src/feeds/mod.sdd`, `Must` 0.2.0) :
/// `None` tant que l'hôte n'en a posé aucune — la résolution d'une récupération retombe alors
/// sur les variables `MIRYAD_FEEDS_*` (`FeedsNetPolicy::from_env`), sinon sur le défaut.
static HOST_POLICY: RwLock<Option<FeedsNetPolicy>> = RwLock::new(None);

/// Pose la politique réseau du module (`src/feeds/mod.sdd`, `Must` 0.2.0) : elle prime sur les
/// variables `MIRYAD_FEEDS_*` et sur le défaut pour toute récupération du module. L'hôte la pose
/// avant tout appel ; sans elle, c'est l'environnement puis le défaut (adresses publiques seules,
/// bornes par défaut) qui gouvernent la garde réseau.
pub fn set_feeds_net_policy(policy: FeedsNetPolicy) {
    // Écriture sans panique : un verrou empoisonné (un autre tenant a paniqué) rend son guard,
    // la pose quand même aboutit — l'hôte qui pose une politique ne doit jamais paniquer.
    let mut slot = HOST_POLICY
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = Some(policy);
}

/// Remet `HOST_POLICY` à `None` (`src/feeds/mod.sdd`, Scenario « un script ne joint pas un
/// service interne ») : les tests du module posent leur politique, puis rendent l'état global à
/// son état initial — sans ce retour à zéro, une pose fuiterait dans les tests parallèles voisins
/// (l'état de module est interdit hors tests, `mod.sdd` `Must not` « Stocker quoi que ce soit »).
#[cfg(test)]
fn reset_feeds_net_policy() {
    let mut slot = HOST_POLICY
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = None;
}

impl FeedsNetPolicy {
    /// Politique issue de l'environnement du processus (`src/feeds/mod.sdd`, `Must` 0.2.0) : le
    /// défaut auquel les variables `MIRYAD_FEEDS_*` sont appliquées — une variable posée remplace
    /// la valeur du défaut, absente, il reste (`src/feeds/policy.sdd`, `Must`). L'accès à
    /// l'environnement du processus reste confiné à cette fonction : `./policy.rs` ne le lit
    /// jamais (`src/feeds/policy.sdd`, `Must not` — `lookup` est le seul accès).
    ///
    /// # Errors
    ///
    /// Rend [`FeedsError::InvalidConfig`] nommant la variable fautive, jamais sa valeur.
    pub fn from_env() -> std::result::Result<Self, FeedsError> {
        Self::default().with_env(|name| std::env::var_os(name))
    }
}

/// La politique réseau d'une récupération (`src/feeds/mod.sdd`, `Must` 0.2.0) : celle que
/// l'hôte a posée ([`set_feeds_net_policy`]), sinon les variables `MIRYAD_FEEDS_*`
/// ([`FeedsNetPolicy::from_env`]), sinon le défaut — adresses publiques seules, bornes par
/// défaut. Une variable illisible porte son code stable et le nom de la variable, jamais sa
/// valeur ([`FeedError::Other`]).
fn resolve_policy() -> Result<FeedsNetPolicy> {
    // Lecture sans panique : un verrou empoisonné (un autre tenant a paniqué) rend son guard.
    let host = HOST_POLICY
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(policy) = host.clone() {
        return Ok(policy);
    }
    FeedsNetPolicy::from_env().map_err(FeedError::from)
}

/// Double cible du motif d'enregistrement Rhai (motif privé de `vynil-core` `src/engine.rs`,
/// refait localement au minimum — `src/feeds/mod.sdd` « Must ») : une même liste d'enregistrements
/// appliquée à un [`Engine`] (l'enregistreur) ou à un [`Module`] (le jumeau module).
#[cfg(feature = "rhai")]
enum Target<'a> {
    /// L'enregistreur : les fonctions tombent dans l'espace de noms global de l'engine.
    Engine(&'a mut Engine),
    /// Le jumeau module : les fonctions s'enregistrent sous un nom court, appelables seulement
    /// qualifiées (`feeds::read`).
    Module(&'a mut Module),
}

/// Une entrée LIBRE du motif, à deux noms : sur l'engine, elle s'enregistre sous `global_name`
/// dans l'espace global ; dans le jumeau module, sous `module_name` en `FnNamespace::Internal` :
/// appelable seulement qualifiée (`feeds::read`), jamais nue.
#[cfg(feature = "rhai")]
fn register_free_at<
    A: 'static,
    const N: usize,
    const X: bool,
    R: Variant + Clone,
    const FALLIBLE: bool,
    FUNC,
>(
    target: &mut Target<'_>,
    global_name: &'static str,
    module_name: &'static str,
    comments: &[&str],
    params: &[&str],
    func: FUNC,
) where
    FUNC: RhaiNativeFunc<A, N, X, R, FALLIBLE> + Send + Sync + 'static,
{
    match target {
        Target::Engine(engine) => {
            let reg = documented(
                FuncRegistration::new(global_name).with_namespace(FnNamespace::Global),
                comments,
                params,
            );
            let _ = reg.register_into_engine(engine, func);
        }
        Target::Module(module) => {
            let reg = documented(
                FuncRegistration::new(module_name).with_namespace(FnNamespace::Internal),
                comments,
                params,
            );
            let _ = reg.set_into_module(module, func);
        }
    }
}

/// One normalized feed entry — the same seven fields and types for Atom and RSS 2.0 alike
/// (`mod.sdd`). `source` is the URL of the feed the entry came from; dates are milliseconds
/// since the UTC epoch, `None` when the source carried none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedEntry {
    /// Stable entry identifier: the source guid/id, or `sha256:` + the lowercase hex SHA-256 of
    /// `url`, one `\n`, then `title` when the source carried none.
    pub guid: String,
    /// The entry's own URL (its first alternate link), empty when the entry carries none.
    pub url: String,
    /// Entry title, empty when absent.
    pub title: String,
    /// Publication instant, UTC milliseconds, `None` when the source carried none.
    pub published: Option<i64>,
    /// Update instant, UTC milliseconds, `None` when the source carried none.
    pub updated: Option<i64>,
    /// Entry body (Atom content, `content:encoded`, falling back to the RSS `description`),
    /// empty when absent.
    pub content: String,
    /// URL of the feed this entry was read from.
    pub source: String,
}

impl FeedEntry {
    /// The entry as a script `map`: `{ guid, url, title, published, updated, content, source }`,
    /// absent dates rendering as the unit `()`.
    #[cfg(feature = "rhai")]
    #[cfg_attr(docsrs, doc(cfg(feature = "rhai")))]
    #[must_use]
    pub fn to_rhai_map(&self) -> Map {
        let mut map = Map::new();
        map.insert("guid".into(), self.guid.as_str().into());
        map.insert("url".into(), self.url.as_str().into());
        map.insert("title".into(), self.title.as_str().into());
        map.insert(
            "published".into(),
            self.published.map_or(Dynamic::UNIT, Dynamic::from),
        );
        map.insert(
            "updated".into(),
            self.updated.map_or(Dynamic::UNIT, Dynamic::from),
        );
        map.insert("content".into(), self.content.as_str().into());
        map.insert("source".into(), self.source.as_str().into());
        map
    }
}

/// The opaque, versioned cursor of [`feed_poll`]: the caller persists it as-is and replays it,
/// never interpreting it. Lost or reset to `()`, it costs a full re-download — never an error,
/// never a loss (`mod.sdd`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedCursor {
    /// Cursor format version, `1` for every cursor this build produces.
    pub v: i64,
    /// The `ETag` of the last fetched body, sent back as `If-None-Match`.
    pub etag: Option<String>,
    /// The `Last-Modified` of the last fetched body, sent back as `If-Modified-Since`.
    pub last_modified: Option<String>,
    /// Guids seen on the last pass, pruned to the guids still present in the current stream
    /// (this is what bounds the cursor).
    pub seen: Vec<String>,
    /// The `since` bound carried through [`feed_read`]'s kernel call; the poll path never
    /// filters on it.
    pub since: Option<i64>,
}

impl Default for FeedCursor {
    fn default() -> Self {
        Self {
            v: CURSOR_VERSION,
            etag: None,
            last_modified: None,
            seen: Vec::new(),
            since: None,
        }
    }
}

impl FeedCursor {
    /// Parses a cursor map. An unknown `v` and any field of the wrong type both raise
    /// [`FeedError::Cursor`] — never a panic (`mod.sdd`).
    ///
    /// # Errors
    ///
    /// Returns [`FeedError::Cursor`] (`FEED-002`) on a version other than `1`, a missing `v`,
    /// or any field of an unexpected type.
    #[cfg(feature = "rhai")]
    #[cfg_attr(docsrs, doc(cfg(feature = "rhai")))]
    pub fn from_map(map: &Map) -> Result<Self> {
        let bad = |what: &str| FeedError::Cursor(format!("malformed feed cursor: {what}"));
        let version = map
            .get("v")
            .ok_or_else(|| bad("missing `v`"))?
            .as_int()
            .map_err(|_| bad("`v` is not an integer"))?;
        if version != CURSOR_VERSION {
            return Err(FeedError::Cursor(format!(
                "unknown cursor version {version}, this build understands {CURSOR_VERSION}"
            )));
        }
        Ok(Self {
            v: CURSOR_VERSION,
            etag: optional_string(map, "etag", &bad)?,
            last_modified: optional_string(map, "last_modified", &bad)?,
            seen: string_array(map, "seen", &bad)?,
            since: optional_int(map, "since", &bad)?,
        })
    }

    /// The cursor as its script `map` form (always all five keys; absent values as the unit `()`).
    #[cfg(feature = "rhai")]
    #[cfg_attr(docsrs, doc(cfg(feature = "rhai")))]
    #[must_use]
    pub fn to_rhai_map(&self) -> Map {
        let mut map = Map::new();
        map.insert("v".into(), self.v.into());
        map.insert(
            "etag".into(),
            self.etag.clone().map_or(Dynamic::UNIT, Dynamic::from),
        );
        map.insert(
            "last_modified".into(),
            self.last_modified.clone().map_or(Dynamic::UNIT, Dynamic::from),
        );
        let seen: Array = self.seen.iter().cloned().map(Dynamic::from).collect();
        map.insert("seen".into(), Dynamic::from(seen));
        map.insert("since".into(), self.since.map_or(Dynamic::UNIT, Dynamic::from));
        map
    }
}

/// One outcome of a poll pass: the new entries, the cursor to persist for the next pass, and
/// whether the body was fetched (`New`) or the server answered `304 Not Modified`
/// (`NotModified`, with no entries and an unchanged cursor).
#[derive(Clone, Debug, PartialEq)]
pub struct FeedPollResult {
    /// Entries whose guid was not in the cursor's `seen` (`New`), or empty (`NotModified`).
    pub entries: Vec<FeedEntry>,
    /// The cursor to persist as-is for the next pass — unchanged on `304`.
    pub cursor: FeedCursor,
    /// `New` or `NotModified`, rendering script-side as `"new"` / `"not_modified"`.
    pub status: PollStatus,
}

/// The status carried by a [`FeedPollResult`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollStatus {
    /// The body was fetched (the first pass, or content changed).
    New,
    /// The server answered `304 Not Modified` to the conditional request.
    NotModified,
}

impl PollStatus {
    /// The stable script-side spelling of the status.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::NotModified => "not_modified",
        }
    }
}

/// Outcome of one HTTP exchange of the kernel.
enum Fetch {
    /// `304 Not Modified`.
    NotModified,
    /// A body was served, with the validators to carry in the next cursor.
    Body {
        bytes: Vec<u8>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

/// One GET of `url` on the live path, as a future: the whole exchange (policy, guarded hops,
/// body) runs in this one future, so the synchronous callers bridge it once with
/// `vynil_core::rt::block_on` and the [`FeedClient`] awaits it with no bridge at all. The
/// request goes out ONLY through [`Fetcher`] under the resolved policy
/// ([`set_feeds_net_policy`], else `MIRYAD_FEEDS_*` via [`FeedsNetPolicy::from_env`], else the
/// default — `mod.sdd`, `Must` 0.2.0) : every failure of the fetcher is
/// [`FeedError::Unavailable`], the single fixed `MRD-FEEDS-002` message, an unreadable URL
/// (syntax, scheme, embedded credentials, length) is [`FeedError::Invalid`]. `If-None-Match` /
/// `If-Modified-Since` from `cursor` when `conditional`, `304` surfaced as
/// [`Fetch::NotModified`]. Without a host identity (`vynil_core::client_name_is_set` false), no
/// request goes out at all: [`FeedError::Other`] names [`crate::set_client_name`]
/// (`src/feeds/mod.sdd`, « Identité de l'hôte »).
async fn fetch_live(url: &str, cursor: &FeedCursor, conditional: bool) -> Result<Fetch> {
    // Identité de l'hôte (`src/feeds/mod.sdd`, « Identité de l'hôte ») : `vynil-core` panique si
    // une requête part avant `set_client_name`. Toute requête réelle vérifie d'abord le nom
    // posé et rend sinon l'erreur nommant la fonction à appeler.
    if !vynil_core::client_name_is_set() {
        return Err(FeedError::Other(
            "feeds: host identity not configured — call set_client_name(...) before any feed request"
                .to_string(),
        ));
    }
    // Normalisation avant toute requête : schéma, hôte, identifiants, longueur (`./policy.rs`).
    let normalized = normalize_url(url).map_err(FeedError::from)?;
    let policy = resolve_policy()?;
    let validators = if conditional {
        Validators {
            etag: cursor.etag.clone(),
            last_modified: cursor.last_modified.clone(),
        }
    } else {
        Validators::default()
    };
    let fetcher = Fetcher::new(policy, Arc::new(SystemResolver));
    match fetcher
        .fetch(&normalized, &validators)
        .await
        .map_err(FeedError::from)?
    {
        FetchOutcome::NotModified => Ok(Fetch::NotModified),
        FetchOutcome::Fetched { body, validators } => Ok(Fetch::Body {
            bytes: body,
            etag: validators.etag,
            last_modified: validators.last_modified,
        }),
    }
}

/// The synchronous fetch of the kernel: the live exchange bridged once by
/// `vynil_core::rt::block_on`.
fn fetch_blocking(url: &str, cursor: &FeedCursor, conditional: bool) -> Result<Fetch> {
    vynil_core::rt::block_on(fetch_live(url, cursor, conditional))
        .map_err(FeedError::from)
        .and_then(|r| r)
}

/// Parses the served body and normalizes it, deduplicating repeated guids (the first entry
/// wins). An empty stream yields no entries; a non-feed body is [`FeedError::Invalid`].
fn normalize(bytes: &[u8], source: &str) -> Result<Vec<FeedEntry>> {
    // An id_generator returning the empty string keeps feed-rs from inventing a random id for
    // entries the source left without one — that emptiness is exactly what the contract below
    // reads as "no guid" (derive or discard, never a random guid).
    let parsed = parser::Builder::new()
        .id_generator(|_links, _title, _uri| String::new())
        .build()
        .parse(bytes)
        .map_err(|e| FeedError::Invalid(e.to_string()))?;
    let mut entries: Vec<FeedEntry> = Vec::with_capacity(parsed.entries.len());
    let mut guid_sofar: HashSet<String> = HashSet::new();
    for entry in &parsed.entries {
        let url = entry_url(entry);
        let title = entry
            .title
            .as_ref()
            .map_or_else(String::new, |t| t.content.clone());
        let guid = if entry.id.is_empty() {
            if url.is_empty() && title.is_empty() {
                // Never an entry with an empty guid, never a panic (`mod.sdd`).
                warn!("feeds: discarding a feed entry with no guid, url or title");
                continue;
            }
            let mut hasher = Sha256::new();
            hasher.update(url.as_bytes());
            hasher.update(b"\n");
            hasher.update(title.as_bytes());
            format!("sha256:{}", hex::encode(hasher.finalize()))
        } else {
            entry.id.clone()
        };
        if !guid_sofar.insert(guid.clone()) {
            continue; // same guid twice in one stream: the first entry wins
        }
        entries.push(FeedEntry {
            guid,
            url,
            title,
            published: entry.published.as_ref().map(|d| d.timestamp().as_millisecond()),
            updated: entry.updated.as_ref().map(|d| d.timestamp().as_millisecond()),
            content: entry
                .content
                .as_ref()
                .and_then(|c| c.body.clone())
                .or_else(|| entry.summary.as_ref().map(|t| t.content.clone()))
                .unwrap_or_default(),
            source: source.to_string(),
        });
    }
    Ok(entries)
}

/// The entry's own URL: its first link without a `rel` (or `rel="alternate"`), falling back to
/// its first link.
fn entry_url(entry: &RsEntry) -> String {
    entry
        .links
        .iter()
        .find(|l| {
            l.rel
                .as_deref()
                .is_none_or(|r| r.eq_ignore_ascii_case("alternate"))
        })
        .or(entry.links.first())
        .map_or_else(String::new, |l| l.href.clone())
}

/// The `feed_read` filter: `published`, at default `updated`, strictly greater than `since`; an
/// entry with no date at all is KEPT (a duplicate is better than a lost novelty).
fn filter_since(entries: Vec<FeedEntry>, since: Option<i64>) -> Vec<FeedEntry> {
    let Some(since) = since else {
        return entries;
    };
    entries
        .into_iter()
        .filter(|e| e.published.or(e.updated).is_none_or(|d| d > since))
        .collect()
}

/// The read logic after the fetch, shared by [`feed_read`] and [`FeedClient::read`]: normalize,
/// then the `since` filter. Pure: no I/O.
fn read_after_fetch(fetched: Fetch, url: &str, since: Option<i64>) -> Result<Vec<FeedEntry>> {
    match fetched {
        // Unconditional requests never earn a 304; kept as the defensive arm, never an error.
        Fetch::NotModified => Ok(Vec::new()),
        Fetch::Body { bytes, .. } => Ok(filter_since(normalize(&bytes, url)?, since)),
    }
}

/// The poll logic after the fetch, shared by [`feed_poll`] and [`FeedClient::poll`]: normalize,
/// keep the guids not in `cursor.seen`, carry the new validators and prune `seen`. Pure: no I/O.
fn poll_after_fetch(fetched: Fetch, url: &str, cursor: &FeedCursor) -> Result<FeedPollResult> {
    match fetched {
        Fetch::NotModified => Ok(FeedPollResult {
            entries: Vec::new(),
            cursor: cursor.clone(),
            status: PollStatus::NotModified,
        }),
        Fetch::Body {
            bytes,
            etag,
            last_modified,
        } => {
            let entries = normalize(&bytes, url)?;
            let new = entries
                .iter()
                .filter(|e| !cursor.seen.contains(&e.guid))
                .cloned()
                .collect();
            let cursor = FeedCursor {
                v: CURSOR_VERSION,
                etag,
                last_modified,
                // Pruned to the guids of the current stream (entries are guid-unique already):
                // this is what bounds the cursor naturally.
                seen: entries.iter().map(|e| e.guid.clone()).collect(),
                since: cursor.since,
            };
            Ok(FeedPollResult {
                entries: new,
                cursor,
                status: PollStatus::New,
            })
        }
    }
}

/// The read kernel: a full unconditional download, normalized and filtered.
fn read_core(url: &str, since: Option<i64>) -> Result<Vec<FeedEntry>> {
    let fetched = fetch_blocking(url, &FeedCursor::default(), false)?;
    read_after_fetch(fetched, url, since)
}

/// The poll kernel.
fn poll_core(url: &str, cursor: &FeedCursor) -> Result<FeedPollResult> {
    let fetched = fetch_blocking(url, cursor, true)?;
    poll_after_fetch(fetched, url, cursor)
}

/// Reads the RSS/Atom feed at `url`: every entry, or only those dated strictly after `since`
/// (UTC milliseconds; an entry with no date at all is kept). No conditional fetch: the stream is
/// downloaded whole every call.
///
/// # Errors
///
/// [`FeedError::Invalid`] on a non-feed body or an unreadable URL, [`FeedError::Unavailable`]
/// on any guarded fetch failure (refused address, resolution, redirect, status, size,
/// timeout, transport — the single fixed `MRD-FEEDS-002` message).
pub fn feed_read(url: &str, since: Option<i64>) -> Result<Vec<FeedEntry>> {
    read_core(url, since)
}

/// Polls the feed at `url` with `cursor`: a conditional fetch (`If-None-Match` /
/// `If-Modified-Since`) and the entries whose guid is not in `cursor.seen` — whatever their date.
/// A `304` renders `status = NotModified` with no entries and the cursor unchanged.
///
/// # Errors
///
/// The [`feed_read`] errors, plus [`FeedError::Cursor`] is impossible here (the cursor is
/// already typed): malformed cursors fail at `FeedCursor::from_map` (the script-map face,
/// `feeds` + `rhai` only).
pub fn feed_poll(url: &str, cursor: &FeedCursor) -> Result<FeedPollResult> {
    poll_core(url, cursor)
}

// ── Script faces and the motif double cible ─────────────────────────────────────
// Same single list (`feeds_fns`) applied to the engine (the registrar, global names
// `feed_read` / `feed_poll`) or to a Module (the twin, short qualified names `feeds::read` /
// `feeds::poll`), following the Target motif of `engine.rs` (issues #19/#20).

/// `///` comment and parameter names of `feed_read` (one source for both faces).
#[cfg(feature = "rhai")]
const FEED_READ_DOC: &[&str] = &[
    "/// Reads the RSS/Atom feed at `url` as an array of entry maps {guid, url, title, published,",
    "/// updated, content, source}, keeping only those dated after `since` ((), i64 UTC",
    "/// milliseconds or DateTimeHandler; an entry with no date at all is kept). Typed failures:",
    "/// FEED-001 (invalid feed), MRD-FEEDS-002 (feed unavailable).",
];
#[cfg(feature = "rhai")]
const FEED_READ_PARAMS: &[&str] = &["url: string", "since: ()|i64|DateTimeHandler", "array"];

/// `///` comment and parameter names of `feed_poll` (one source for both faces).
#[cfg(feature = "rhai")]
const FEED_POLL_DOC: &[&str] = &[
    "/// Polls the feed at `url` with the opaque versioned `cursor` (() on the first pass, the",
    "/// map returned last time after): map {entries, cursor, status} with status \"new\" or",
    "/// \"not_modified\" (a 304 keeps the cursor unchanged). Typed failures: FEED-001, FEED-002.",
];
#[cfg(feature = "rhai")]
const FEED_POLL_PARAMS: &[&str] = &["url: string", "cursor: ()|map", "map"];

/// The `since` argument of `feed_read`: `()`, i64 UTC milliseconds, or a [`DateTimeHandler`]
/// read through its UTC instant (same convention as `prometheus.sdd`).
#[cfg(feature = "rhai")]
fn parse_since(value: &Dynamic) -> RhaiRes<Option<i64>> {
    if value.is_unit() {
        return Ok(None);
    }
    if let Ok(millis) = value.as_int() {
        return Ok(Some(millis));
    }
    if let Some(handler) = value.clone().try_cast::<DateTimeHandler>() {
        return Ok(Some(handler.date.with_timezone(&chrono::Utc).timestamp_millis()));
    }
    Err(rhai_err_str(
        "feed_read: since must be (), an i64 of UTC milliseconds or a DateTimeHandler".to_string(),
    ))
}

/// Script face of the read kernel.
#[cfg(feature = "rhai")]
fn read_script(url: &str, since: &Dynamic) -> RhaiRes<Array> {
    let since = parse_since(since)?;
    let entries = read_core(url, since).map_err(rhai_err)?;
    Ok(entries
        .into_iter()
        .map(|e| Dynamic::from(e.to_rhai_map()))
        .collect())
}

/// Script face of the poll kernel: `()` is the empty cursor, a map is parsed by
/// [`FeedCursor::from_map`], anything else is a typed cursor error.
#[cfg(feature = "rhai")]
fn poll_script(url: &str, cursor: &Dynamic) -> RhaiRes<Map> {
    let cursor = if cursor.is_unit() {
        FeedCursor::default()
    } else if let Some(map) = cursor.clone().try_cast::<Map>() {
        FeedCursor::from_map(&map).map_err(rhai_err)?
    } else {
        return Err(rhai_err(FeedError::Cursor(format!(
            "expected () or a cursor map, found {}",
            cursor.type_name()
        ))));
    };
    let result = poll_core(url, &cursor).map_err(rhai_err)?;
    let entries: Array = result
        .entries
        .into_iter()
        .map(|e| Dynamic::from(e.to_rhai_map()))
        .collect();
    let mut map = Map::new();
    map.insert("entries".into(), Dynamic::from(entries));
    map.insert("cursor".into(), Dynamic::from(result.cursor.to_rhai_map()));
    map.insert("status".into(), result.status.as_str().into());
    Ok(map)
}

/// The `feeds` group defined once (motif double cible): each entry is a name, its function, its
/// parameter names and its `///` comment (both under `metadata` only), applied to the engine or
/// the module.
#[cfg(feature = "rhai")]
fn feeds_fns(target: &mut Target<'_>) {
    register_free_at(
        target,
        "feed_read",
        "read",
        FEED_READ_DOC,
        FEED_READ_PARAMS,
        |url: ImmutableString, since: Dynamic| read_script(url.as_str(), &since),
    );
    register_free_at(
        target,
        "feed_poll",
        "poll",
        FEED_POLL_DOC,
        FEED_POLL_PARAMS,
        |url: ImmutableString, cursor: Dynamic| poll_script(url.as_str(), &cursor),
    );
}

/// Registers `feed_read` and `feed_poll` on a Rhai engine (global namespace). Additive and
/// idempotent: callable alone on a fresh [`Engine`]. Never called by `Script::new_bare` — the
/// network is never auto-wired (`mod.sdd`).
///
/// Module twin: [`feeds_module`] — same single `feeds_fns` list, same semantics.
#[cfg(feature = "rhai")]
#[cfg_attr(docsrs, doc(cfg(feature = "rhai")))]
pub fn feeds_rhai_register(engine: &mut Engine) {
    feeds_fns(&mut Target::Engine(engine));
}

/// Module twin of [`feeds_rhai_register`]: the same two functions under short qualified names
/// (`feeds::read`, `feeds::poll` when registered under `feeds`), registrable by
/// [`Engine::register_static_module`]. A twin that drifts from its registrar is a defect: both
/// share the single `feeds_fns` list.
#[cfg(feature = "rhai")]
#[cfg_attr(docsrs, doc(cfg(feature = "rhai")))]
#[must_use]
pub fn feeds_module() -> Module {
    let mut module = Module::new();
    feeds_fns(&mut Target::Module(&mut module));
    module
}

/// Async-first client of the feeds kernel (`mod.sdd`, `FeedClient`): the same fetch, parse,
/// filter and cursor logic as [`feed_read`] / [`feed_poll`], awaited instead of bridged. Cheap to
/// clone; it holds no state of its own — the cursor stays with the caller, and every request
/// goes out through [`Fetcher`] under the policy of the module (`set_feeds_net_policy`, else
/// `MIRYAD_FEEDS_*`, else the default — `mod.sdd`, `Must` 0.2.0 : the host client is gone).
#[derive(Clone, Debug)]
pub struct FeedClient;

impl Default for FeedClient {
    fn default() -> Self {
        Self::new()
    }
}

impl FeedClient {
    /// A client with the default fetch: the policy of the module, the system resolver.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// Reads the feed at `url` (async, no `block_on`): see [`feed_read`].
    ///
    /// # Errors
    ///
    /// The [`feed_read`] errors.
    pub async fn read(&self, url: &str, since: Option<i64>) -> Result<Vec<FeedEntry>> {
        let fetched = fetch_live(url, &FeedCursor::default(), false).await?;
        read_after_fetch(fetched, url, since)
    }

    /// Polls the feed at `url` with `cursor` (async, no `block_on`): see [`feed_poll`].
    ///
    /// # Errors
    ///
    /// The [`feed_poll`] errors.
    pub async fn poll(&self, url: &str, cursor: &FeedCursor) -> Result<FeedPollResult> {
        let fetched = fetch_live(url, cursor, true).await?;
        poll_after_fetch(fetched, url, cursor)
    }
}

/// One optional string field of a cursor map: absent or `()` is `None`, a string is `Some`,
/// anything else is a malformed-cursor error.
#[cfg(feature = "rhai")]
fn optional_string(map: &Map, key: &str, bad: &dyn Fn(&str) -> FeedError) -> Result<Option<String>> {
    let Some(value) = map.get(key) else {
        return Ok(None);
    };
    if value.is_unit() {
        return Ok(None);
    }
    value
        .clone()
        .try_cast::<String>()
        .map(Some)
        .ok_or_else(|| bad(&format!("`{key}` is not a string")))
}

/// One optional i64 field of a cursor map, same rule as [`optional_string`].
#[cfg(feature = "rhai")]
fn optional_int(map: &Map, key: &str, bad: &dyn Fn(&str) -> FeedError) -> Result<Option<i64>> {
    let Some(value) = map.get(key) else {
        return Ok(None);
    };
    if value.is_unit() {
        return Ok(None);
    }
    value
        .as_int()
        .map(Some)
        .map_err(|_| bad(&format!("`{key}` is not an integer")))
}

/// One string-array field of a cursor map: absent is empty, anything else than an array of
/// strings is a malformed-cursor error.
#[cfg(feature = "rhai")]
fn string_array(map: &Map, key: &str, bad: &dyn Fn(&str) -> FeedError) -> Result<Vec<String>> {
    let Some(value) = map.get(key) else {
        return Ok(Vec::new());
    };
    let items = value
        .clone()
        .into_array()
        .map_err(|_| bad(&format!("`{key}` is not an array")))?;
    items
        .into_iter()
        .map(|item| {
            item.try_cast::<String>()
                .ok_or_else(|| bad(&format!("`{key}` holds a non-string")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::{MockServer, prelude::GET};
    #[cfg(feature = "rhai")]
    use rhai::{Engine, Scope};
    use std::{io::Read as _, net::TcpListener};
    use vynil_core::set_client_name;

    // ── Harnais de capture `tracing` ──────────────────────────────────────────
    // Copie locale du minimum du module privé `test_capture` de `vynil-core`
    // (`src/test_capture.sdd`, issue #80) : un subscriber de capture confiné au fil courant.
    // `tracing-core` calcule l'intérêt d'un callsite auprès du seul défaut DU FIL QUI LE
    // DÉCOUVRE tant qu'un seul dispatcher est enregistré : un test voisin sans subscriber peut
    // mettre un callsite en cache à « jamais » et vider la capture d'un autre.
    mod test_capture {
        use std::sync::{Arc, Mutex};
        use tracing_subscriber::layer::SubscriberExt as _;

        /// Un champ d'évènement capturé : nom du champ, valeur formatée par `Debug`.
        #[derive(Clone)]
        pub(super) struct CapturedEvent {
            field: &'static str,
            value: String,
        }

        /// Exécute `run` sous un subscriber de capture confiné au fil courant et rend sa sortie
        /// et les évènements, dans l'ordre d'émission.
        pub(super) fn capture_events<T>(run: impl FnOnce() -> T) -> (T, Vec<CapturedEvent>) {
            keep_callsite_interest_shared();
            let captured = Arc::new(Mutex::new(Vec::new()));
            let subscriber =
                tracing_subscriber::registry::Registry::default().with(CaptureLayer(Arc::clone(&captured)));
            let out = tracing::subscriber::with_default(subscriber, run);
            (out, captured.lock().unwrap().clone())
        }

        /// Rend les seules valeurs du champ `message`, dans l'ordre.
        pub(super) fn messages(events: &[CapturedEvent]) -> Vec<String> {
            events
                .iter()
                .filter(|event| event.field == "message")
                .map(|event| event.value.clone())
                .collect()
        }

        // Tant qu'un seul dispatcher est enregistré, `tracing-core` calcule l'intérêt d'un
        // callsite auprès du seul défaut DU FIL QUI LE DÉCOUVRE : deux dispatchers inertes
        // vivent aussi longtemps que le processus et interdisent ce raccourci, sans rien
        // installer en global.
        fn keep_callsite_interest_shared() {
            static INERT: std::sync::OnceLock<[tracing::Dispatch; 2]> = std::sync::OnceLock::new();
            INERT.get_or_init(|| {
                std::array::from_fn(|_| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()))
            });
        }

        /// Couche de capture : retient (champ, valeur formatée par `Debug`) de CHAQUE champ de
        /// chaque évènement, dans l'ordre d'émission.
        struct CaptureLayer(Arc<Mutex<Vec<CapturedEvent>>>);

        impl<S: tracing::Subscriber> tracing_subscriber::layer::Layer<S> for CaptureLayer {
            fn on_event(&self, event: &tracing::Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
                let mut visitor = FieldCollect(Vec::new());
                event.record(&mut visitor);
                let mut sink = self.0.lock().unwrap();
                for (field, value) in visitor.0 {
                    sink.push(CapturedEvent { field, value });
                }
            }
        }

        /// Seul `record_debug` est implémenté : le champ `message` arrive en `fmt::Arguments`
        /// (rendu SANS guillemets) et les champs chaîne passent par le `record_str` par défaut →
        /// `record_debug` (rendus AVEC guillemets).
        struct FieldCollect(Vec<(&'static str, String)>);

        impl tracing::field::Visit for FieldCollect {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.push((field.name(), format!("{value:?}")));
            }
        }
    }

    // ── Fixtures de flux en dur ────────────────────────────────────────────────

    const ATOM_TWO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Flux de test</title>
  <link href="http://example.org/"/>
  <updated>2026-01-01T00:00:00Z</updated>
  <id>urn:uuid:feed-atom</id>
  <entry>
    <title>Premiere entree</title>
    <link href="http://example.org/1"/>
    <id>g1</id>
    <updated>2026-01-01T00:00:00Z</updated>
    <published>2026-01-01T00:00:00Z</published>
    <content>Contenu 1</content>
  </entry>
  <entry>
    <title>Deuxieme entree</title>
    <link href="http://example.org/2"/>
    <id>g2</id>
    <updated>2026-01-01T00:00:00Z</updated>
    <published>2026-01-01T00:00:00Z</published>
    <content>Contenu 2</content>
  </entry>
</feed>
"#;

    // Mêmes deux entrées en RSS 2.0 (`description` = le corps, `pubDate` = la publication).
    const RSS_TWO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0">
  <channel>
    <title>Flux de test</title>
    <link>http://example.org/</link>
    <description>Flux de test</description>
    <item>
      <title>Premiere entree</title>
      <link>http://example.org/1</link>
      <guid>g1</guid>
      <pubDate>Thu, 01 Jan 2026 00:00:00 +0000</pubDate>
      <description>Contenu 1</description>
    </item>
    <item>
      <title>Deuxieme entree</title>
      <link>http://example.org/2</link>
      <guid>g2</guid>
      <pubDate>Thu, 01 Jan 2026 00:00:00 +0000</pubDate>
      <description>Contenu 2</description>
    </item>
  </channel>
</rss>
"#;

    // g1, g2 de 2026 + g3 republiée avec une date ANTERIEURE à toutes les autres (2020).
    fn atom_three_with_old() -> String {
        ATOM_TWO.replace(
            "</feed>",
            r#"  <entry>
    <title>Troisieme entree</title>
    <link href="http://example.org/3"/>
    <id>g3</id>
    <updated>2020-01-01T00:00:00Z</updated>
    <published>2020-01-01T00:00:00Z</published>
    <content>Contenu 3</content>
  </entry>
</feed>
"#,
        )
    }

    // g1 seul (élagage de `seen`).
    fn atom_only_g1() -> String {
        let full = ATOM_TWO;
        let cut = full
            .find("  <entry>\n    <title>Deuxieme")
            .expect("fixture connue");
        format!("{}</feed>\n", &full[..cut])
    }

    // Une entrée datée + une entrée SANS AUCUNE date (jamais published ni updated).
    fn atom_dated_and_undated() -> String {
        ATOM_TWO.replace(
            "</feed>",
            r#"  <entry>
    <title>Sans date</title>
    <link href="http://example.org/nodate"/>
    <id>g9</id>
    <content>Corps sans date</content>
  </entry>
</feed>
"#,
        )
    }

    // Entrée sans guid mais avec url et titre : guid dérivé sha256.
    const ATOM_NO_GUID: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Flux sans guid</title>
  <updated>2026-01-01T00:00:00Z</updated>
  <id>urn:uuid:feed-noguid</id>
  <entry>
    <title>Sans guid</title>
    <link href="http://example.org/4"/>
    <updated>2026-01-01T00:00:00Z</updated>
  </entry>
</feed>
"#;

    // Un guid normal + une entrée SANS guid, SANS url et SANS titre (écartée + warn).
    fn atom_with_empty_entry() -> String {
        ATOM_TWO.replace(
            "</feed>",
            "  <entry>\n    <content>corps orphelin</content>\n  </entry>\n</feed>\n",
        )
    }

    // Flux sans aucune entrée (Handles « flux vide »).
    const ATOM_NONE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Flux vide</title>
  <updated>2026-01-01T00:00:00Z</updated>
  <id>urn:uuid:feed-empty</id>
</feed>
"#;

    // Deux fois le même guid dans un même flux (Handles « entrées en double »).
    fn atom_double_g1() -> String {
        let mut item = String::new();
        let start = ATOM_TWO.find("  <entry>").expect("fixture connue");
        let end = ATOM_TWO
            .find("  <entry>\n    <title>Deuxieme")
            .expect("fixture connue");
        item.push_str(&ATOM_TWO[start..end]);
        format!("{}{}\n</feed>\n", &ATOM_TWO[..start], item.repeat(2).trim_end())
    }

    fn set_name() {
        // Toute requête réelle vérifie d'abord l'identité posée (`vynil_core::client_name_is_set`,
        // `src/feeds/mod.sdd` « Identité de l'hôte ») et le `User-Agent` de la récupération la
        // porte ; aucune face feeds n'asserte le nom lui-même.
        set_client_name(|| "vynil-core-tests".to_string());
    }

    // ── Politique réseau des tests ────────────────────────────────────────────
    // `HOST_POLICY` est un état global du module : posé par un test, il fuiterait dans les
    // lectures loopback des tests voisins et corromptrait la phase « politique par défaut »
    // du Scenario « un script ne joint pas un service interne ». Un seul verrou sérialise les
    // tests qui touchent à la politique ; chacun pose la sienne puis la remet à `None`
    // (`reset_feeds_net_policy`).

    static NET: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Prend le verrou des tests réseau : sérialise l'accès à `HOST_POLICY`. Mutex `tokio` :
    /// les corps `#[tokio::test]` lèvent l'attente entre les `.await` (clippy
    /// `await_holding_lock` ne vise que les mutex `std`) ; les deux `#[test]` synchrones le
    /// prennent via un runtime temporaire.
    async fn net() -> tokio::sync::MutexGuard<'static, ()> {
        NET.lock().await
    }

    /// Pose la politique autorisant le loopback : les serveurs de test (`MockServer`,
    /// `silent_server`) écoutent sur `127.0.0.1`, que la politique par défaut (adresses
    /// publiques seules) refuserait.
    fn allow_loopback() {
        set_feeds_net_policy(FeedsNetPolicy {
            allowed_cidrs: vec!["127.0.0.1/32".parse().expect("préfixe CIDR valide")],
            ..FeedsNetPolicy::default()
        });
    }

    fn ms(y: i32, m: u32, d: u32) -> i64 {
        chrono::TimeZone::with_ymd_and_hms(&chrono::Utc, y, m, d, 0, 0, 0)
            .single()
            .expect("instant valide")
            .timestamp_millis()
    }

    fn url_on(server: &MockServer, path: &str) -> String {
        format!("{}/{}", server.base_url(), path)
    }

    /// Serveur HTTP brut qui accepte la connexion sans JAMAIS répondre (silence) : aucune ligne
    /// de statut n'est émise, l'échéance de la politique coupe la récupération.
    fn silent_server() -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0_u8; 4096];
                let _ = stream.read(&mut buf);
                // aucune ligne de statut n'est émise : la connexion meurt sans réponse
            }
        });
        addr
    }

    /// Écouteur de sonde lié sur l'adresse REFUSÉE d'une cible (par exemple `127.0.0.2:0` —
    /// sous Linux toute la plage `127.0.0.0/8` est locale) : il compte TOUTE connexion qui y
    /// arriverait. La preuve que la garde n'a jamais contacté la cible : si le récupérateur
    /// avait laissé passer la requête, le compteur bougerait. Le fil reste bloqué sur
    /// `accept` (aucune connexion n'est attendue) ; il meurt avec le processus de test.
    fn probe_server(bind: &str) -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = TcpListener::bind(bind).expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&connections);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if let Ok(mut stream) = stream {
                    let mut buf = [0_u8; 4096];
                    let _ = stream.read(&mut buf);
                }
            }
        });
        (addr, connections)
    }

    /// Les six variables `MIRYAD_FEEDS_*` de la garde (`./policy.rs`) et le contrôle
    /// d'absence : l'environnement du processus n'en pose AUCUNE (les tests ne le modifient
    /// jamais, `unsafe` interdit — motif de `feeds_mcp.rs` dans miryad-core) ; une variable
    /// posée fuiterait dans les tests qui lisent le repli « aucune politique posée ».
    fn assert_no_feeds_env_vars() {
        const VARIABLES: [&str; 6] = [
            "MIRYAD_FEEDS_ALLOWED_CIDRS",
            "MIRYAD_FEEDS_ALLOWED_HOSTS",
            "MIRYAD_FEEDS_DENIED_CIDRS",
            "MIRYAD_FEEDS_MAX_BYTES",
            "MIRYAD_FEEDS_TIMEOUT_SECS",
            "MIRYAD_FEEDS_MAX_REDIRECTS",
        ];
        let faultives: Vec<&str> = VARIABLES
            .into_iter()
            .filter(|nom| std::env::var_os(nom).is_some())
            .collect();
        assert!(
            faultives.is_empty(),
            "l'environnement pose {} : retirez-les de l'environnement avant de lancer ces tests \
             (leurs valeurs ne sont pas affichées ici).",
            faultives.join(", ")
        );
    }

    // Navigation des sorties de script côté Rust : Dynamic ne s'indexe pas en Rust.
    #[cfg(feature = "rhai")]
    fn key(v: &Dynamic, k: &str) -> Dynamic {
        v.clone()
            .cast::<Map>()
            .into_iter()
            .find(|(n, _)| n == k)
            .map(|(_, d)| d)
            .expect("la clé est présente dans la map")
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « Atom et RSS 2.0 donnent les mêmes FeedEntry »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_atom_et_rss2_donnent_les_memes_feed_entry() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/atom.xml");
            then.status(200)
                .header("content-type", "application/atom+xml")
                .body(ATOM_TWO);
        });
        server.mock(|when, then| {
            when.method(GET).path("/rss.xml");
            then.status(200)
                .header("content-type", "application/rss+xml")
                .body(RSS_TWO);
        });
        let atom_url = url_on(&server, "atom.xml");
        let rss_url = url_on(&server, "rss.xml");
        let atom = feed_read(&atom_url, None).expect("flux Atom lu");
        let rss = feed_read(&rss_url, None).expect("flux RSS 2.0 lu");
        assert_eq!(atom.len(), 2);
        assert_eq!(rss.len(), 2, "mêmes deux entrées dans les deux syntaxes");
        let fields = |e: &FeedEntry| {
            (
                e.guid.clone(),
                e.url.clone(),
                e.title.clone(),
                e.published,
                e.content.clone(),
            )
        };
        let a: Vec<_> = atom.iter().map(fields).collect();
        let r: Vec<_> = rss.iter().map(fields).collect();
        assert_eq!(a, r, "guid, url, title, published et content identiques");
        assert_eq!(a[0].2, "Premiere entree");
        assert_eq!(a[0].3, Some(ms(2026, 1, 1)), "i64 millisecondes UTC");
        // `source` : l'URL du flux d'où vient l'entrée (seule divergence légitime).
        assert_eq!(atom[0].source, atom_url);
        assert_eq!(rss[0].source, rss_url);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « premier passage puis passage sans changement »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_premier_passage_puis_passage_sans_changement() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        let conditional = server.mock(|when, then| {
            when.method(GET).path("/f.xml").header("if-none-match", "\"a\"");
            then.status(304);
        });
        let full = server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200)
                .header("ETag", "\"a\"")
                .header("Last-Modified", "x")
                .body(ATOM_TWO);
        });
        let url = url_on(&server, "f.xml");
        let first = feed_poll(&url, &FeedCursor::default()).expect("premier passage");
        assert_eq!(first.status, PollStatus::New);
        assert_eq!(first.entries.len(), 2, "toutes les entrées au premier passage");
        assert_eq!(first.cursor.etag.as_deref(), Some("\"a\""));
        assert_eq!(first.cursor.last_modified.as_deref(), Some("x"));
        assert_eq!(first.cursor.seen, vec!["g1", "g2"]);
        let second = feed_poll(&url, &first.cursor).expect("second passage");
        assert_eq!(second.status, PollStatus::NotModified);
        assert!(second.entries.is_empty(), "not_modified : aucune entrée");
        assert_eq!(
            second.cursor, first.cursor,
            "curseur strictement égal à celui passé"
        );
        conditional.assert_calls(1);
        full.assert_calls(1);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « nouvelle entrée et republication à date ancienne »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_nouvelle_entree_republiee_a_date_ancienne() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(atom_three_with_old());
        });
        let cursor = FeedCursor {
            seen: vec!["g1".to_string(), "g2".to_string()],
            ..FeedCursor::default()
        };
        let out = feed_poll(&url_on(&server, "f.xml"), &cursor).expect("rejoué");
        let guids: Vec<String> = out.entries.iter().map(|e| e.guid.clone()).collect();
        assert_eq!(
            guids,
            vec!["g3"],
            "seule g3 est nouvelle, quelle que soit sa date"
        );
        assert_eq!(out.entries[0].published, Some(ms(2020, 1, 1)));
    }

    // Correctif 0.10.1 (`feed-rs` 3.1, dates `jiff`) : la valeur en ms UTC tient pour une date à fuseau
    // non UTC et à fraction de seconde (les autres fixtures sont en UTC, à la seconde entière).
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_date_a_fuseau_et_fraction_rendue_en_ms_utc() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(
                r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>t</title>
  <id>urn:f</id>
  <updated>2020-01-01T00:30:00.456+01:00</updated>
  <entry>
    <id>g1</id>
    <title>e</title>
    <updated>2020-01-01T00:30:00.456+01:00</updated>
    <published>2020-01-01T02:00:00.123+02:00</published>
  </entry>
</feed>"#,
            );
        });
        let out = feed_poll(&url_on(&server, "f.xml"), &FeedCursor::default()).expect("lu");
        // 02:00:00.123+02:00 = 2020-01-01T00:00:00.123Z ; 00:30:00.456+01:00 = 2019-12-31T23:30:00.456Z.
        assert_eq!(out.entries[0].published, Some(ms(2020, 1, 1) + 123));
        assert_eq!(
            out.entries[0].updated,
            Some(ms(2019, 12, 31) + 23 * 3_600_000 + 30 * 60_000 + 456)
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « entrée sans date ou sans guid »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_entree_sans_date_gardee_en_rust() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(atom_dated_and_undated());
        });
        let url = url_on(&server, "f.xml");
        // Face Rust : l'entrée sans AUCUNE date est GARDÉE malgré un `since` postérieur, ses
        // champs de date valant None.
        let kept = feed_read(&url, Some(ms(2030, 1, 1))).expect("filtre sans erreur");
        assert_eq!(
            kept.len(),
            1,
            "la datée de 2026 est filtrée, la sans-date est gardée"
        );
        assert_eq!(kept[0].guid, "g9");
        assert_eq!(kept[0].published, None);
        assert_eq!(kept[0].updated, None);
    }

    // Même Scenario, face script (issue #78) : le champ de date vaut `()` et les formes de
    // `since` sont acceptées. Assertions inchangées, gate `rhai` (la face n'existe que là).
    #[cfg(feature = "rhai")]
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_entree_sans_date_gardee_en_script() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(atom_dated_and_undated());
        });
        let url = url_on(&server, "f.xml");
        let mut engine = Engine::new();
        feeds_rhai_register(&mut engine);
        let mut scope = Scope::new();
        let handler = vynil_core::chrono::DateTimeHandler {
            date: chrono::Local::now(),
        };
        scope.push("h", handler);
        let since_ms = ms(2030, 1, 1);
        for source in [
            format!("feed_read(\"{url}\", {since_ms})"),
            format!("feed_read(\"{url}\", h)"),
        ] {
            let out = engine
                .eval_with_scope::<Dynamic>(&mut scope, &source)
                .unwrap_or_else(|e| panic!("since {source} : {e}"));
            let entries = out.into_array().expect("tableau de maps");
            assert_eq!(entries.len(), 1, "une seule entrée gardée pour {source}");
            let e0 = &entries[0];
            assert_eq!(key(e0, "guid").into_string().unwrap(), "g9");
            assert!(key(e0, "published").is_unit(), "la date absente se rend ()");
            assert!(key(e0, "updated").is_unit());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_guid_derive_sha256_identique_dun_passage_a_lautre() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(ATOM_NO_GUID);
        });
        let url = url_on(&server, "f.xml");
        let first = feed_read(&url, None).expect("première lecture");
        let second = feed_read(&url, None).expect("seconde lecture");
        assert_eq!(first.len(), 1);
        // hash contracté verrouillé par la valeur Littérale mesurée (echo -n url\n Sans guid |
        // sha256sum), pas par la reformulation du même code que l'implémentation.
        assert_eq!(
            first[0].guid, "sha256:98ead5da8374ae599e2d0c1a0a59d846e87721110774b4a2c7978f8fa058e287",
            "guid dérivé = sha256: + hex SHA-256 de url + \\n + title"
        );
        assert_eq!(first[0].guid, second[0].guid, "identique d'un passage à l'autre");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_entree_sans_guid_url_ni_titre_ecartee_avec_warn() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(atom_with_empty_entry());
        });
        // Harnais local `test_capture` (copie du module privé de `vynil-core`,
        // `src/test_capture.sdd`) : capture confinée au fil courant, assertions inchangées.
        let (out, events) = test_capture::capture_events(|| feed_read(&url_on(&server, "f.xml"), None));
        let out = out.expect("le flux valide est lu");
        assert_eq!(
            out.len(),
            2,
            "les deux entrées guidées survivent, l'entrée vide est écartée"
        );
        assert_eq!(
            out.iter().map(|e| e.guid.as_str()).collect::<Vec<_>>(),
            vec!["g1", "g2"]
        );
        let warns = test_capture::messages(&events);
        assert!(
            warns.iter().any(|w| w.contains("no guid")),
            "un warn est émis pour l'entrée écartée, capturé : {warns:?}"
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « curseur de version inconnue »
    // ══════════════════════════════════════════════════════════════════════

    // Gate `rhai` (issue #78) : `FeedCursor::from_map` et le `try` de script sont la face
    // script — le noyau typé (`feed_poll`) ne voit jamais un map mal formé.
    #[cfg(feature = "rhai")]
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_curseur_version_inconnue_refuse_sans_panique() {
        let _net = net().await;
        set_name();
        allow_loopback();
        // Face Rust : from_map refuse v != 1 et tout champ mal formé par FeedError::Cursor.
        // Les entiers d'un map viennent des littéraux de script rhai, des `i64` (`INT`).
        let mut bad = Map::new();
        bad.insert("v".into(), Dynamic::from(2_i64));
        let err = FeedCursor::from_map(&bad).expect_err("v: 2 refusé");
        assert!(
            matches!(&err, FeedError::Cursor(m) if m.contains("version 2")),
            "FeedCursor attendu, obtenu : {err:?}"
        );
        let mut bad_field = Map::new();
        bad_field.insert("v".into(), Dynamic::from(1_i64));
        bad_field.insert("etag".into(), Dynamic::from(7_i64));
        assert!(
            matches!(FeedCursor::from_map(&bad_field), Err(FeedError::Cursor(_))),
            "un champ de mauvais type rend la même erreur"
        );
        // Face script : un `try` de script rattrape l'échec, sans panique.
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(ATOM_TWO);
        });
        let mut engine = Engine::new();
        feeds_rhai_register(&mut engine);
        let url = url_on(&server, "f.xml");
        let out = engine
            .eval::<String>(&format!(
                "let msg = \"aucune erreur\"; \
                 try {{ feed_poll(\"{url}\", #{{ v: 2 }}); }} \
                 catch (err) {{ msg = err; }} \
                 msg"
            ))
            .expect("le try rattrape l'erreur de curseur");
        assert_ne!(out, "aucune erreur", "l'appel doit échouer");
        assert!(out.contains("FEED-002"), "le code stable est porté : {out}");
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « un curseur de vynil-core est accepté »
    // ══════════════════════════════════════════════════════════════════════

    // Gate `rhai` (issue #78) : AC-1 du DSD `miryad-connectors/feeds` — la map de curseur à
    // cinq clés `{ v, etag, last_modified, seen, since }` produite par `vynil-core` 0.11.0
    // (mêmes clés, mêmes types : absences en `()`) passe à `feed_poll` telle quelle : acceptée
    // (jamais FEED-002), puis le sondage rend `not_modified` face au même `ETag`, le curseur
    // rendu étant strictement égal au curseur passé. Aucun changement de code de production.
    #[cfg(feature = "rhai")]
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_un_curseur_de_vynil_core_est_accepte() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        let conditional = server.mock(|when, then| {
            when.method(GET).path("/f.xml").header("if-none-match", "\"a\"");
            then.status(304);
        });
        let full = server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).header("ETag", "\"a\"").body(ATOM_TWO);
        });
        let url = url_on(&server, "f.xml");
        let mut engine = Engine::new();
        feeds_rhai_register(&mut engine);
        // La map de curseur de `vynil-core` 0.11.0 : cinq clés, absences en ().
        let mut cursor = Map::new();
        cursor.insert("v".into(), Dynamic::from(1_i64));
        cursor.insert("etag".into(), Dynamic::from("\"a\""));
        cursor.insert("last_modified".into(), Dynamic::UNIT);
        let seen: Array = ["g1", "g2"].into_iter().map(Dynamic::from).collect();
        cursor.insert("seen".into(), Dynamic::from(seen));
        cursor.insert("since".into(), Dynamic::UNIT);
        let mut scope = Scope::new();
        scope.push("cursor", cursor.clone());
        let out = engine
            .eval_with_scope::<Dynamic>(&mut scope, &format!("feed_poll(\"{url}\", cursor)"))
            .expect("la map de curseur de vynil-core est acceptée");
        assert_eq!(key(&out, "status").into_string().unwrap(), "not_modified");
        assert!(
            key(&out, "entries")
                .into_array()
                .expect("tableau d'entrées")
                .is_empty(),
            "not_modified : aucune entrée"
        );
        assert_eq!(
            key(&out, "cursor").to_string(),
            Dynamic::from(cursor).to_string(),
            "curseur rendu strictement égal au curseur passé"
        );
        conditional.assert_calls(1);
        full.assert_calls(0);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « seen est élagué »
    // ══════════════════════════════════════════════════════════════════════

    // Réécrit sans rhai (issue #78) : la map de script ne servait qu'à CONSTRUIRE le curseur —
    // le noyau Rust porte le même curseur en forme typée, assertion inchangée.
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_seen_est_elague() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(atom_only_g1());
        });
        let cursor = FeedCursor {
            seen: vec!["g1".to_string(), "g2".to_string(), "g3".to_string()],
            ..FeedCursor::default()
        };
        let out = feed_poll(&url_on(&server, "f.xml"), &cursor).expect("rejoué");
        let guids: Vec<String> = out.cursor.seen.clone();
        assert_eq!(guids, vec!["g1"], "seuls les guid du flux courant survivent");
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « perdre le curseur ne perd rien »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_perdre_le_curseur_ne_perd_rien() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(ATOM_TWO);
        });
        let url = url_on(&server, "f.xml");
        let first = feed_poll(&url, &FeedCursor::default()).expect("premier passage");
        assert_eq!(first.entries.len(), 2);
        // Curseur « perdu » : remis à la valeur par défaut (le `()` côté script).
        let again = feed_poll(&url, &FeedCursor::default()).expect("re-téléchargement");
        assert_eq!(again.status, PollStatus::New);
        assert_eq!(
            again.entries.len(),
            2,
            "toutes les entrées rendues comme nouvelles"
        );
        assert_eq!(
            again.entries.iter().map(|e| e.guid.clone()).collect::<Vec<_>>(),
            first.entries.iter().map(|e| e.guid.clone()).collect::<Vec<_>>()
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « flux invalide, réponse non-XML, délai »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_flux_invalide_non_xml_silence_et_500() {
        let _net = net().await;
        set_name();
        // Politique de test : loopback autorisé (les serveurs écoutent sur 127.0.0.1) et délai
        // d'une seconde — le serveur silencieux est coupé par l'échéance de la récupération
        // plutôt que d'attendre le délai par défaut de dix secondes.
        set_feeds_net_policy(FeedsNetPolicy {
            allowed_cidrs: vec!["127.0.0.1/32".parse().expect("préfixe CIDR valide")],
            timeout_secs: 1,
            ..FeedsNetPolicy::default()
        });
        // 200 + corps « not xml » → FeedInvalid (FEED-001).
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/nope");
            then.status(200).body("not xml");
        });
        server.mock(|when, then| {
            when.method(GET).path("/boom");
            then.status(500).body("oops");
        });
        let err = feed_read(&url_on(&server, "nope"), None).expect_err("corps non-XML refusé");
        assert!(
            matches!(err, FeedError::Invalid(_)),
            "FeedInvalid attendu, obtenu : {err:?}"
        );
        // 500 → Unavailable, au message fixe de la garde (« Erreur réseau unique », décision
        // 2027-01-02 : les échecs ne se distinguent pas, le statut n'est plus porté).
        let err = feed_read(&url_on(&server, "boom"), None).expect_err("500 refusé");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        assert_eq!(
            err.to_string(),
            FeedsError::FeedUnavailable.to_string(),
            "le message fixe est celui de la garde"
        );
        // Source injoignable → la même erreur fixe qu'une panne.
        let err = feed_read("http://127.0.0.1:1/f.xml", None).expect_err("port fermé");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        // Silence (serveur qui ne répond jamais rien) → Unavailable, coupé par l'échéance
        // d'une seconde de la politique de test.
        let addr = silent_server();
        let err = feed_read(&format!("http://{addr}/f.xml"), None).expect_err("silence fatal");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        reset_feeds_net_policy();
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « feeds_module équivaut à feeds_rhai_register »
    // ══════════════════════════════════════════════════════════════════════

    // Gate `rhai` (issue #78) : les deux voies sont la face script.
    #[cfg(feature = "rhai")]
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_feeds_module_equivaut_a_feeds_rhai_register() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).header("ETag", "\"a\"").body(ATOM_TWO);
        });
        let url = url_on(&server, "f.xml");
        let mut global = Engine::new();
        feeds_rhai_register(&mut global);
        let mut twin = Engine::new();
        twin.register_static_module("feeds", feeds_module().into());
        let a = global
            .eval::<Dynamic>(&format!("feed_read(\"{url}\", ())"))
            .expect("voie enregistreur");
        let b = twin
            .eval::<Dynamic>(&format!("feeds::read(\"{url}\", ())"))
            .expect("voie jumeau");
        assert_eq!(
            a.to_string(),
            b.to_string(),
            "read : même résultat sous les deux voies"
        );
        let a = global
            .eval::<Dynamic>(&format!("feed_poll(\"{url}\", ())"))
            .expect("poll enregistreur");
        let b = twin
            .eval::<Dynamic>(&format!("feeds::poll(\"{url}\", ())"))
            .expect("poll jumeau");
        assert_eq!(
            a.to_string(),
            b.to_string(),
            "poll : même résultat sous les deux voies"
        );
        assert_eq!(key(&a, "status").into_string().unwrap(), "new");
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « fonctions documentées sous metadata (feeds) »
    // ══════════════════════════════════════════════════════════════════════

    #[cfg(feature = "metadata")]
    #[test]
    fn scenario_fonctions_documentees_sous_metadata() {
        // Aucune requête n'est émise : rien n'est appelé, seules les inscriptions portent les
        // métadonnées.
        let mut engine = Engine::new();
        engine.register_static_module("feeds", feeds_module().into());
        let documentees: Vec<(String, Vec<String>, usize, String)> = engine.collect_fn_metadata(
            None,
            |f| {
                Some((
                    f.metadata.name.to_string(),
                    f.metadata.params_info.iter().map(ToString::to_string).collect(),
                    f.metadata.comments.len(),
                    f.metadata.return_type.to_string(),
                ))
            },
            false,
        );
        for (nom, retour) in [("read", "array"), ("poll", "map")] {
            let entree = documentees
                .iter()
                .find(|(n, _, _, _)| n == nom)
                .unwrap_or_else(|| panic!("{nom} absente des métadonnées : {documentees:?}"));
            assert!(entree.2 > 0, "{nom} doit porter un commentaire /// non vide");
            let joints = entree.1.join(",");
            assert!(
                joints.contains("url"),
                "{nom} doit nommer ses paramètres : {joints}"
            );
            assert_eq!(entree.3, retour, "{nom} doit nommer son type de retour");
        }
        let joints = documentees
            .iter()
            .find(|(n, _, _, _)| n == "read")
            .map_or_default(|(_, p, _, _)| p.join(","));
        assert!(
            joints.contains("since"),
            "read nomme son paramètre since : {joints}"
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Verrous des Must/Handles sans Scenario propre
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn flux_vide_rend_seen_vide_sans_erreur() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(ATOM_NONE);
        });
        let out = feed_poll(&url_on(&server, "f.xml"), &FeedCursor::default()).expect("flux vide");
        assert_eq!(out.status, PollStatus::New);
        assert!(out.entries.is_empty(), "flux vide : aucune entrée");
        assert!(out.cursor.seen.is_empty(), "curseur mis à jour, seen vidé");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn doublon_de_guid_dans_un_flux_rend_une_entree() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(atom_double_g1());
        });
        let out = feed_read(&url_on(&server, "f.xml"), None).expect("doublons tolérés");
        assert_eq!(
            out.len(),
            1,
            "guid identique = une seule entrée, la première gagne"
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « un script ne joint pas un service interne » (`src/feeds/mod.sdd`, 0.2.0)
    // ══════════════════════════════════════════════════════════════════════

    // `feed_read` / `feed_poll` visent un serveur de flux local sous la politique par défaut
    // (adresses publiques seules) — adresse littérale et nom qui y résout : chacun échoue en
    // `FeedError::Unavailable`, sans qu'aucune requête n'arrive. Sous une politique où l'hôte
    // autorise cette adresse, la lecture ET le sondage réussissent. Redirection depuis une
    // origine autorisée vers une adresse refusée (cible `127.0.0.2`, portée dans
    // `denied_cidrs` — origine et cible distinguables par la politique) : refusée sans que la
    // cible ne soit jamais contactée — l'écouteur de sonde lié sur `127.0.0.2` compte toute
    // connexion qui y arriverait.
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_un_script_ne_joint_pas_un_service_interne() {
        // L'environnement du processus ne pose aucune variable `MIRYAD_FEEDS_*` ; la phase
        // « politique par défaut » ci-dessous ne doit voir AUCUNE pose concurrente non plus :
        // `HOST_POLICY` est un état global du module.
        let _net = net().await;
        set_name();
        assert_no_feeds_env_vars();
        reset_feeds_net_policy();

        let server = MockServer::start();
        let feed = server.mock(|when, then| {
            when.method(GET).path("/feed.xml");
            then.status(200)
                .header("content-type", "application/atom+xml")
                .body(ATOM_TWO);
        });
        // Adresse littérale du serveur ; `localhost` résout vers elle (127.0.0.1 et ::1 d'après
        // /etc/hosts) — les deux adresses sont privées, le nom est refusé sous la politique par
        // défaut comme la littérale.
        let literal = format!("http://127.0.0.1:{}/feed.xml", server.port());
        let named = format!("http://localhost:{}/feed.xml", server.port());

        // ── Phase 1 : politique par défaut, aucune requête ne part ────────────────
        let err = feed_read(&literal, None)
            .expect_err("adresse littérale privée refusée sous la politique par défaut");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        let err = feed_poll(&literal, &FeedCursor::default())
            .expect_err("feed_poll refuse l'adresse littérale privée par défaut");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        let err =
            feed_read(&named, None).expect_err("nom résolvant vers une adresse privée refusé par défaut");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        let err = feed_poll(&named, &FeedCursor::default())
            .expect_err("feed_poll refuse le nom résolvant vers une adresse privée par défaut");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        feed.assert_calls(0);

        // ── Phase 2 : l'hôte autorise l'adresse, la lecture et le sondage réussissent ──
        set_feeds_net_policy(FeedsNetPolicy {
            allowed_cidrs: vec!["127.0.0.1/32".parse().expect("préfixe CIDR valide")],
            ..FeedsNetPolicy::default()
        });
        let entries = feed_read(&literal, None).expect("adresse autorisée par la politique posée");
        assert_eq!(entries.len(), 2, "les deux entrées du flux Atom");
        let polled =
            feed_poll(&literal, &FeedCursor::default()).expect("feed_poll autorisé par la politique posée");
        assert_eq!(polled.status, PollStatus::New);
        assert_eq!(
            polled.entries.len(),
            2,
            "les deux entrées du flux au premier passage"
        );
        feed.assert_calls(2);

        // ── Phase 3 : redirection depuis une origine autorisée vers une adresse refusée ──
        // Origine (`127.0.0.1`, dans `allowed_cidrs`) et cible (`127.0.0.2`, dans
        // `denied_cidrs`) sont distinguables par la politique. L'écouteur de sonde lié sur
        // `127.0.0.2` compte toute connexion qui y arriverait : la garde doit refuser la
        // redirection sans jamais contacter la cible.
        let (probe, probe_connections) = probe_server("127.0.0.2:0");
        let vers_interne = server.mock(|when, then| {
            when.method(GET).path("/vers-interne");
            then.status(302)
                .header("location", format!("http://127.0.0.2:{}/feed.xml", probe.port()));
        });
        set_feeds_net_policy(FeedsNetPolicy {
            allowed_cidrs: vec!["127.0.0.1/32".parse().expect("préfixe CIDR valide")],
            denied_cidrs: vec!["127.0.0.2/32".parse().expect("préfixe CIDR valide")],
            ..FeedsNetPolicy::default()
        });
        let err = feed_read(&url_on(&server, "vers-interne"), None)
            .expect_err("redirection vers l'adresse refusée : refusée");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        let err = feed_poll(&url_on(&server, "vers-interne"), &FeedCursor::default())
            .expect_err("feed_poll refuse la redirection vers l'adresse refusée");
        assert!(
            matches!(err, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {err:?}"
        );
        assert_eq!(
            probe_connections.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "aucune requête ne doit arriver à la cible refusée : la sonde liée sur 127.0.0.2 \
             n'a rien entendu"
        );
        vers_interne.assert_calls(2);
        reset_feeds_net_policy();
    }

    // Repli quand aucune politique n'est posée (`src/feeds/mod.sdd`, `Must` 0.2.0) : `HOST_POLICY`
    // laissée à `None`, `resolve_policy` retombe sur `FeedsNetPolicy::from_env` — l'environnement
    // du processus, que ces tests ne modifient jamais (`unsafe` interdit ; la sémantique « une
    // variable posée remplace la valeur reçue » est verrouillée par les tests `with_env` de
    // `./policy.rs`). Environnement propre — aucune variable `MIRYAD_FEEDS_*` —, le repli rend le
    // défaut : adresses publiques seules, bornes par défaut. Une politique posée par l'hôte, elle,
    // prime : c'est elle qui est rendue telle quelle.
    #[tokio::test(flavor = "multi_thread")]
    async fn resolve_policy_sans_politique_posee_tombe_sur_lenvironnement_puis_le_defaut() {
        let _net = net().await;
        assert_no_feeds_env_vars();
        reset_feeds_net_policy();
        let policy = resolve_policy().expect("environnement propre : le repli ne peut pas échouer");
        assert_eq!(
            policy,
            FeedsNetPolicy::default(),
            "aucune politique posée, aucune variable : le défaut s'applique"
        );
        set_feeds_net_policy(FeedsNetPolicy {
            timeout_secs: 7,
            ..FeedsNetPolicy::default()
        });
        let posed = resolve_policy().expect("politique posée : la lecture n'échoue pas");
        assert_eq!(
            posed.timeout_secs, 7,
            "la politique posée prime sur l'environnement et le défaut"
        );
        reset_feeds_net_policy();
    }

    // Le `User-Agent` reçu est le nom posé par `set_client_name` (`./fetch.sdd`, `Must` : « le
    // `User-Agent` est le nom de client posé par `set_client_name` »). `set_name` pose
    // « vynil-core-tests » — le nom que tout test de ce binaire pose (le premier posé gagne :
    // `vynil-core` garde la première identité, `OnceLock`). Le mock exige exactement cet
    // en-tête : une requête portant autre chose ne matcherait pas et ne serait pas comptée.
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_user_agent_recu_est_le_nom_pos_par_set_client_name() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        let avec_le_nom = server.mock(|when, then| {
            when.method(GET)
                .path("/f.xml")
                .header("user-agent", "vynil-core-tests");
            then.status(200).body(ATOM_TWO);
        });
        let entries = feed_read(&url_on(&server, "f.xml"), None)
            .expect("la requête portant le nom posé matche le mock qui l'exige");
        assert_eq!(entries.len(), 2, "les deux entrées du flux Atom");
        avec_le_nom.assert_calls(1);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenarios « FeedClient » (mod.sdd, lot E)
    // ══════════════════════════════════════════════════════════════════════

    // Scenario « Verrou du défaut corrigé » (mod.sdd, lot E) : hors runtime tokio, `feed_read` et
    // `feed_poll` rendent leurs entrées sans panique (un seul `block_on` par appel, dans le chemin du
    // fetch). Un second `block_on` imbriqué casserait ce test en panique ou en erreur.
    #[test]
    fn verrou_defaut_corrige_hors_runtime_rend_les_entrees() {
        // Prise du verrou via un runtime temporaire (mutex `tokio`) : le verrou sérialise les
        // tests réseau, mais c'est `feed_read` HORS runtime qui est testé ici.
        let lock_runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime temporaire du verrou de test");
        let _net = lock_runtime.block_on(net());
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(ATOM_TWO);
        });
        let url = url_on(&server, "f.xml");
        let read = feed_read(&url, None).expect("feed_read hors runtime tokio");
        assert_eq!(read.len(), 2, "les deux entrées du flux Atom");
        let polled = feed_poll(&url, &FeedCursor::default()).expect("feed_poll hors runtime tokio");
        assert_eq!(polled.entries.len(), 2, "premier passage : les deux entrées");
        assert_eq!(
            polled.entries, read,
            "feed_poll rend les mêmes entrées que feed_read"
        );
    }

    // Scenario « Verrou du défaut corrigé » (suite) : sous un runtime `current_thread` (défaut de
    // `#[tokio::test]`), les deux fonctions rendent l'erreur explicite du pont, jamais une panique.
    #[tokio::test]
    async fn verrou_defaut_corrige_current_thread_erreur_explicite() {
        set_name();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(ATOM_TWO);
        });
        let url = url_on(&server, "f.xml");
        let err = feed_read(&url, None).expect_err("feed_read sous current_thread : erreur explicite");
        assert!(
            err.to_string().contains("requires a multi-thread tokio runtime"),
            "message explicite du pont attendu, obtenu : {err}"
        );
        let err = feed_poll(&url, &FeedCursor::default())
            .expect_err("feed_poll sous current_thread : erreur explicite");
        assert!(
            err.to_string().contains("requires a multi-thread tokio runtime"),
            "message explicite du pont attendu, obtenu : {err}"
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « une annulation reste typée »
    // ══════════════════════════════════════════════════════════════════════

    // Scenario « une annulation reste typée » (`src/feeds/mod.sdd`) : un `CancelToken` déjà annulé
    // posé par `vynil_core::cancel::scope` — le pont `rt::block_on` refuse la requête sans la
    // poller et rend `vynil_core::Error::Cancelled`, que la conversion porte typée en
    // `FeedError::Cancelled`, jamais dans `Other`. La requête ne part pas (jeton annulé à
    // l'entrée du pont) : aucun serveur, aucun réseau — un port fermé suffit.
    #[test]
    fn scenario_une_annulation_reste_typee() {
        set_name();
        let token = vynil_core::cancel::CancelToken::new();
        token.cancel();
        let err = vynil_core::cancel::scope(&token, || feed_read("http://127.0.0.1:1/f.xml", None))
            .expect_err("jeton déjà annulé : l'appel échoue");
        assert!(
            matches!(err, FeedError::Cancelled),
            "Cancelled attendu, obtenu : {err:?}"
        );
        assert_eq!(
            err.to_string(),
            "CANCEL-001 operation cancelled",
            "le message contracté est exact"
        );
    }

    // Scenario « FeedClient lit sans bloquer le runtime » : sous un runtime `current_thread`,
    // le `read` async rend les entrées que `feed_read` rend sur un runtime multi-thread.
    #[test]
    fn scenario_feedclient_lit_sans_bloquer_le_runtime() {
        // Prise du verrou via un runtime temporaire (mutex `tokio`) : c'est `FeedClient::read`
        // sous `current_thread` qui est testé, pas le verrou.
        let lock_runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime temporaire du verrou de test");
        let _net = lock_runtime.block_on(net());
        set_name();
        allow_loopback();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).body(ATOM_TWO);
        });
        let url = url_on(&server, "f.xml");
        let reference = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime multi-thread de référence");
        let expected = reference
            .block_on(async { feed_read(&url, None) })
            .expect("feed_read de référence sur multi-thread");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime current_thread");
        let got = runtime
            .block_on(FeedClient::new().read(&url, None))
            .expect("FeedClient::read sous current_thread");
        assert_eq!(got.len(), 2, "les deux entrées du flux Atom");
        assert_eq!(got, expected, "mêmes entrées que feed_read");
    }

    // Scenario « FeedClient::poll équivaut à feed_poll » : même séquence (premier passage puis
    // passage conditionnel) par le client async et par le noyau synchrone, mêmes valeurs.
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_feedclient_poll_equivaut_a_feed_poll() {
        let _net = net().await;
        set_name();
        allow_loopback();
        let server = MockServer::start();
        let conditional = server.mock(|when, then| {
            when.method(GET).path("/f.xml").header("if-none-match", "\"a\"");
            then.status(304);
        });
        server.mock(|when, then| {
            when.method(GET).path("/f.xml");
            then.status(200).header("ETag", "\"a\"").body(ATOM_TWO);
        });
        let url = url_on(&server, "f.xml");
        let client = FeedClient::new();
        let first = client
            .poll(&url, &FeedCursor::default())
            .await
            .expect("premier passage async");
        assert_eq!(first.status, PollStatus::New);
        let second = client
            .poll(&url, &first.cursor)
            .await
            .expect("second passage async");
        assert_eq!(second.status, PollStatus::NotModified);
        assert_eq!(second.cursor, first.cursor, "curseur égal à celui passé");

        let sync_first = feed_poll(&url, &FeedCursor::default()).expect("premier passage sync");
        let sync_second = feed_poll(&url, &sync_first.cursor).expect("second passage sync");
        assert_eq!(first.status, sync_first.status);
        assert_eq!(first.entries, sync_first.entries);
        assert_eq!(first.cursor, sync_first.cursor);
        assert_eq!(second.status, sync_second.status);
        assert_eq!(second.cursor, sync_second.cursor);
        assert!(second.entries.is_empty() && sync_second.entries.is_empty());
        conditional.assert_calls(2);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « le jeton de la query ne fuit pas »
    // ══════════════════════════════════════════════════════════════════════

    // `mod.sdd` « Sans URL dans les erreurs » (DSD `miryad-connectors` `NFR-3`) : une URL de
    // flux privé peut garder un jeton dans sa query. Sous la politique par défaut, l'adresse
    // littérale privée est refusée avant toute requête — et tout échec de la garde est
    // `Unavailable`, au message fixe de la garde : ni `Display` ni `Debug` ne peuvent montrer
    // le jeton, sur les deux voies Rust.
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_le_jeton_de_la_query_ne_fuit_pas() {
        const SECRET: &str = "s3cr3t";
        const TOKEN_URL: &str = "http://127.0.0.1:1/feed?token=s3cr3t";
        let _net = net().await;
        reset_feeds_net_policy();
        set_name();
        // Face Rust synchrone : `feed_read` (pont `block_on` une fois).
        let sync = feed_read(TOKEN_URL, None).expect_err("adresse refusée par la garde");
        assert!(
            matches!(sync, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {sync:?}"
        );
        // Face Rust async : `FeedClient::read` (même noyau, sans pont).
        let async_face = FeedClient::new()
            .read(TOKEN_URL, None)
            .await
            .expect_err("adresse refusée par la garde");
        assert!(
            matches!(async_face, FeedError::Unavailable),
            "Unavailable attendu, obtenu : {async_face:?}"
        );
        for message in [
            sync.to_string(),
            format!("{sync:?}"),
            async_face.to_string(),
            format!("{async_face:?}"),
        ] {
            assert!(!message.contains(SECRET), "le jeton de la query fuit : {message}");
        }
    }

    // Même Scenario, face script (issue #78) : le message porté par le `try` de script — la
    // chaîne `source()` complète (`vynil_core::error_chain`) — ne montre pas le jeton.
    #[cfg(feature = "rhai")]
    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_le_jeton_de_la_query_ne_fuit_pas_en_script() {
        const SECRET: &str = "s3cr3t";
        let _net = net().await;
        reset_feeds_net_policy();
        set_name();
        let mut engine = Engine::new();
        feeds_rhai_register(&mut engine);
        let out = engine
            .eval::<String>(
                "let msg = \"aucune erreur\"; \
                 try { feed_read(\"http://127.0.0.1:1/feed?token=s3cr3t\", ()); } \
                 catch (err) { msg = err; } \
                 msg",
            )
            .expect("le try rattrape l'échec de la garde");
        assert_ne!(out, "aucune erreur", "l'appel doit échouer");
        assert!(
            !out.contains(SECRET),
            "le jeton de la query fuit dans le message de script : {out}"
        );
    }

    // « Erreur réseau unique » (décision 2027-01-02, `mod.sdd` « Erreurs ») :
    // `FeedError::Unavailable` est une variante nue qui porte EXACTEMENT le message fixe de
    // `FeedsError::FeedUnavailable` — jamais d'URL, d'adresse, de statut ni de corps.
    #[test]
    fn verrou_indisponible_message_fixe_de_la_garde() {
        assert_eq!(
            FeedError::Unavailable.to_string(),
            FeedsError::FeedUnavailable.to_string()
        );
        assert_eq!(
            FeedError::Unavailable.to_string(),
            "MRD-FEEDS-002: feed unavailable"
        );
        assert_eq!(format!("{:?}", FeedError::Unavailable), "Unavailable");
    }

    #[test]
    fn feed_entry_se_serialise_en_forme_normalisee() {
        let e = FeedEntry {
            guid: "g1".to_string(),
            url: "http://example.org/1".to_string(),
            title: "T".to_string(),
            published: Some(1),
            updated: None,
            content: "c".to_string(),
            source: "http://example.org/f".to_string(),
        };
        let json = serde_json::to_value(&e).expect("FeedEntry est sérialisable");
        assert_eq!(
            json,
            serde_json::json!({
                "guid": "g1",
                "url": "http://example.org/1",
                "title": "T",
                "published": 1,
                "updated": null,
                "content": "c",
                "source": "http://example.org/f"
            })
        );
        let back: FeedEntry = serde_json::from_value(json).expect("round-trip serde");
        assert_eq!(back, e);
    }

    // Part script du même contrat (issue #78) : le rendu `to_rhai_map`, gate `rhai`.
    #[cfg(feature = "rhai")]
    #[test]
    fn feed_entry_to_rhai_map_sept_champs() {
        let e = FeedEntry {
            guid: "g1".to_string(),
            url: "http://example.org/1".to_string(),
            title: "T".to_string(),
            published: Some(1),
            updated: None,
            content: "c".to_string(),
            source: "http://example.org/f".to_string(),
        };
        let map = e.to_rhai_map();
        assert_eq!(map.len(), 7, "les sept champs");
        assert!(map["updated"].is_unit(), "None se rend () côté script");
    }

    // Gate `rhai` (issue #78) : `to_rhai_map` / `from_map` sont la face script du curseur.
    #[cfg(feature = "rhai")]
    #[test]
    fn curseur_rhai_map_roundtrip_opaque() {
        let c = FeedCursor {
            v: CURSOR_VERSION,
            etag: Some("\"a\"".to_string()),
            last_modified: None,
            seen: vec!["g1".to_string()],
            since: Some(5),
        };
        let map = c.to_rhai_map();
        assert_eq!(FeedCursor::from_map(&map).expect("rejouable tel quel"), c);
        // La map rend toujours les cinq clés, les absences en ().
        let empty = FeedCursor::default().to_rhai_map();
        assert_eq!(empty.len(), 5);
        assert!(empty["last_modified"].is_unit());
        assert_eq!(
            FeedCursor::from_map(&empty).expect("par défaut rejouable"),
            FeedCursor::default()
        );
        // Un curseur sans `v` est mal formé, jamais un curseur vierge toléré.
        let mut no_v = Map::new();
        no_v.insert("seen".into(), Dynamic::from(Array::new()));
        assert!(matches!(FeedCursor::from_map(&no_v), Err(FeedError::Cursor(_))));
    }

    #[test]
    fn statut_script_noms_stables() {
        assert_eq!(PollStatus::New.as_str(), "new");
        assert_eq!(PollStatus::NotModified.as_str(), "not_modified");
    }

    // `Scenario: sans la feature feeds, rien n'existe` — verrouillé par le `cfg` des
    // déclarations de ./lib.rs et la compilation chaque-feature-isolée de la batterie
    // (`cargo hack check --each-feature`) : convention de la crate, pas de `trybuild` (lib.sdd).
}
