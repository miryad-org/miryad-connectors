//! Shared read kernel of the Prometheus and Loki protocol clients (issue vynil-org/vynil-core#57).
//!
//! Design principle: **the host configures, the script queries**. Unlike [`vynil_core::http::RestClient`],
//! which a script builds itself (URL, headers), that is unacceptable here: tokens must never be
//! visible from a script and the tenant must never be modifiable by it. The kernel therefore
//! exposes a host-configured Rust client ([`crate::query_client::QueryClient`], built from [`crate::query_client::QueryClientConfig`]),
//! bounded streaming reads (series, points, lines and bytes ceilings; never a silent truncation),
//! the auto step computation and typed errors ([`crate::query_client::QueryError`], the sole error
//! type of the kernel and of the two connectors).
//!
//! The two connectors (feature `prometheus`, feature `loki`) are only response- and request-shapes
//! laid on top of it; this module has no Rhai surface of its own — a host module is registered
//! by the host, under the name it chooses (see `query_client.sdd`).

use std::{
    cell::RefCell,
    collections::VecDeque,
    fmt,
    io::{self, Read as _},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use vynil_core::http::RestClient;

/// Authentication the host may configure on a [`QueryClient`]. All variants are OPTIONAL: no
/// authentication by default (tenant-only deployments via `X-Scope-OrgID` are the nominal case),
/// and adding one never changes the contract seen by scripts.
#[derive(Clone, Default)]
pub enum QueryAuth {
    /// No authentication (default).
    #[default]
    None,
    /// `Authorization: Bearer <token>`.
    Bearer(String),
    /// HTTP basic access authentication.
    Basic {
        /// User name.
        username: String,
        /// Password.
        password: String,
    },
    /// Mutual TLS client identity (PEM material).
    Mtls {
        /// Client certificate, PEM.
        cert_pem: String,
        /// Client private key, PEM.
        key_pem: String,
    },
}

// The token, password and PEM material never appear in a Debug output (query_client.sdd,
// `Must` « N'inclure AUCUN jeton ni URL à identifiants dans un message, un log ou un Debug »).
impl fmt::Debug for QueryAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Bearer(_) => f.write_str("Bearer(<redacted>)"),
            Self::Basic { username, .. } => f
                .debug_struct("Basic")
                .field("username", username)
                .field("password", &"<redacted>")
                .finish(),
            Self::Mtls { .. } => f.write_str("Mtls(<redacted>)"),
        }
    }
}

/// Always-active volume ceilings (`query_client.sdd`, `Must` « Tenir les plafonds »). There is
/// no implicit « unlimited »: the safe [`Default`] values are finite, the host raises or lowers
/// them.
#[derive(Clone, Debug)]
pub struct QueryLimits {
    /// Maximum number of result elements (series for Prometheus, streams for Loki) rendered
    /// per read; reaching it truncates, it never errors.
    pub max_series: usize,
    /// Maximum number of samples per range read, driving the auto step (see
    /// [`QueryClient::resolve_step`]).
    pub max_points: usize,
    /// Maximum number of log lines per read (Loki-side ceiling; the kernel counts elements, the
    /// connector maps lines onto them).
    pub max_lines: usize,
    /// Maximum number of response bytes read; reaching it truncates (or yields
    /// [`QueryError::TooLarge`] when the first element alone exceeds it).
    pub max_bytes: usize,
}

impl Default for QueryLimits {
    fn default() -> Self {
        Self {
            max_series: 10_000,
            max_points: 11_000,
            max_lines: 10_000,
            max_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Host-side configuration of a [`QueryClient`]. Scripts never read or write any of it.
#[derive(Clone)]
pub struct QueryClientConfig {
    /// Scheme + authority of the server, e.g. `https://mimir.example.com` (validated at
    /// [`QueryClient::new`]).
    pub base_url: String,
    /// Path prefix between the authority and the API: `/prometheus` for Mimir, empty for a bare
    /// Prometheus.
    pub path_prefix: String,
    /// Tenant sent as `X-Scope-OrgID`, when the deployment is multi-tenant.
    pub tenant: Option<String>,
    /// Authentication material, optional and extensible, never exposed.
    pub auth: QueryAuth,
    /// Server CA certificate (PEM), validated at [`QueryClient::new`].
    pub server_ca: Option<String>,
    /// Request deadline, an ABSOLUTE budget posed before the send: it preempts the send (connection
    /// and waiting for the response headers) as well as the streaming body read. A silent server
    /// fails with [`QueryError::Timeout`] at the deadline, not after the non-configurable client
    /// timeout of [`vynil_core::http::RestClient`].
    pub timeout: Duration,
    /// Volume ceilings.
    pub limits: QueryLimits,
}

impl Default for QueryClientConfig {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            path_prefix: String::new(),
            tenant: None,
            auth: QueryAuth::None,
            server_ca: None,
            timeout: Duration::from_secs(30),
            limits: QueryLimits::default(),
        }
    }
}

/// `base_url` rendue dans un `Debug` : schéma + autorité + chemin, sans userinfo, query ni
/// fragment (`src/observability/query_client.sdd`, `Must` « Debug de `QueryClientConfig` » — une URL à
/// identifiants n'est jamais recopiée, et le fragment peut porter un jeton comme la query).
/// Une URL illisible n'est pas recopiée non plus (Scenario « `base_url` à identifiants jamais
/// affichée ») : parse impossible, pas d'hôte, ou schéma autre que http(s) — `admin:s3cr3t@…`
/// se parse avec le schéma « admin », aucun hôte, et son chemin porte le credential —
/// toutes rendues `<unreadable base_url>`.
fn redacted_base_url(raw: &str) -> String {
    let Ok(parsed) = url::Url::parse(raw) else {
        return "<unreadable base_url>".to_string();
    };
    let Some(host) = parsed.host_str() else {
        return "<unreadable base_url>".to_string();
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return "<unreadable base_url>".to_string();
    }
    let port = match parsed.port() {
        Some(p) => format!(":{p}"),
        None => String::new(),
    };
    format!("{}://{host}{port}{}", parsed.scheme(), parsed.path())
}

// Auth values are redacted; the tenant is not authentication material but a routing label. The
// base_url is shown without userinfo nor query — a credential-bearing URL never appears in a
// Debug (`src/observability/query_client.sdd`, `Must` « Debug de QueryClientConfig », Scenario « base_url à
// identifiants jamais affichée »).
impl fmt::Debug for QueryClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryClientConfig")
            .field("base_url", &redacted_base_url(&self.base_url))
            .field("path_prefix", &self.path_prefix)
            .field("tenant", &self.tenant)
            .field("auth", &self.auth)
            .field("server_ca", &self.server_ca.as_ref().map(|_| "<pem>"))
            .field("timeout", &self.timeout)
            .field("limits", &self.limits)
            .finish()
    }
}

/// Outcome of one bounded streaming read: everything COMPLÈTELY read before a ceiling was hit,
/// plus what truncation (if any) stopped the read.
#[derive(Clone, Debug)]
pub struct QueryOutcome<T> {
    /// Elements fully read and decoded, in server order.
    pub items: Vec<T>,
    /// `true` when a ceiling stopped the read — never rendered without this flag set.
    pub truncated: bool,
    /// `data.resultType` of the response envelope, when present (`"matrix"`, `"vector"`,
    /// `"streams"`, …).
    pub result_type: Option<String>,
}

/// Typed failure of a protocol read client — the sole error type of the kernel and of the two
/// connectors (`src/observability/query_client.sdd`, « Erreurs »), never wrapped in a crate-level error.
///
/// Discriminable by matching on the variant, never by comparing strings. Each [`std::fmt::Display`]
/// carries a stable code `QUERY-001` … `QUERY-009` (in the order below), a searchable identifier
/// like `KEY-ALGO-001` and `CANCEL-001`. No Display ever embeds a token or a credential-bearing
/// URL — [`Self::Timeout`] and [`Self::Unreachable`] carry host and path only.
#[derive(thiserror::Error, Debug)]
pub enum QueryError {
    /// The request deadline elapsed, during connection or body read (QUERY-001).
    #[error("QUERY-001 query timed out: {host}{path}")]
    Timeout {
        /// Server host (never a full URL).
        host: String,
        /// Request path.
        path: String,
    },
    /// The server rejected the query syntax; its message is PRESERVED — useful to whoever wrote
    /// the query (QUERY-002).
    #[error("QUERY-002 query syntax error: {0}")]
    Syntax(String),
    /// HTTP 429, with `Retry-After` when the server sent a parseable one (QUERY-003).
    #[error(
        "QUERY-003 rate limited{}",
        .retry_after
        .map_or_default(|d| format!(", retry after {}s", d.as_secs()))
    )]
    RateLimited {
        /// Server-suggested retry delay, when present and parseable as seconds.
        retry_after: Option<Duration>,
    },
    /// HTTP 401 or 403 (QUERY-004).
    #[error("QUERY-004 unauthorized")]
    Unauthorized,
    /// The FIRST response element alone exceeded the byte ceiling (QUERY-005). Later ceilings
    /// truncate instead of failing — see [`QueryOutcome::truncated`].
    #[error("QUERY-005 first result element exceeds the byte ceiling")]
    TooLarge,
    /// An explicit step would yield more points than `max_points` (QUERY-006). Carries the
    /// minimum accepted step.
    #[error("QUERY-006 explicit step too fine, minimum accepted step is {min_step_seconds}s")]
    StepTooFine {
        /// Smallest step (seconds) keeping the range within the points ceiling.
        min_step_seconds: u64,
    },
    /// A non-finite value (`±Inf`) was encountered in a result (QUERY-007).
    #[error("QUERY-007 non-finite value in result")]
    NonFinite,
    /// The source could not be reached (QUERY-008).
    #[error("QUERY-008 query source unreachable: {host}{path}")]
    Unreachable {
        /// Server host (never a full URL).
        host: String,
        /// Request path.
        path: String,
    },
    /// A response of unexpected shape: non-conforming JSON, or `status: "error"` without a known
    /// `errorType` (QUERY-009). Never a panic.
    #[error("QUERY-009 unexpected response shape: {0}")]
    BadResponse(String),
    /// The `vynil-core` cancellation token of the calling thread was cancelled during a
    /// synchronous read: `rt::block_on` refused the operation (before or during), the read is
    /// abandoned, never half-done (`src/observability/query_client.sdd`, Scenario « une annulation reste typée »).
    /// Its `Display` carries the stable code `CANCEL-001`.
    #[error("CANCEL-001 operation cancelled")]
    Cancelled,
    /// Catch-all (`src/observability/query_client.sdd`, « Erreurs ») : toute autre erreur de `vynil-core` —
    /// dont le pont tokio refusé (`rt::block_on` sur un runtime `current_thread`), porté tel
    /// quel. Aucune `reqwest::Error` n'est exposée avec son URL : le repli la rend sans URL.
    #[error("Error: {0}")]
    Other(String),
}

impl From<vynil_core::Error> for QueryError {
    fn from(err: vynil_core::Error) -> Self {
        match err {
            // Le pont `rt::block_on` et `RestClient::http_get_async` portent leurs échecs de
            // transport ici : l'URL est retirée (`without_url`) — une URL de client peut garder
            // un jeton dans sa query (`src/observability/query_client.sdd`, « Aucune reqwest::Error exposée »).
            vynil_core::Error::ReqwestError(e) => Self::Other(e.without_url().to_string()),
            // Le pont tokio refusé (`rt::block_on` sur un runtime `current_thread`) porte son
            // message en `Other` : le porter tel quel, sans double préfixe `Error:`.
            vynil_core::Error::Other(s) => Self::Other(s),
            // Annulation par le jeton de `vynil-core` (`rt::block_on` sous `cancel::scope`) :
            // portée typée, jamais dans `Other`.
            vynil_core::Error::Cancelled => Self::Cancelled,
            other => Self::Other(other.to_string()),
        }
    }
}

/// Host-configured read client, the base of the Prometheus and Loki connectors. Cheap to clone.
#[derive(Clone)]
pub struct QueryClient {
    config: Arc<QueryClientConfig>,
    host: String,
    rest: RestClient,
}

impl fmt::Debug for QueryClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The RestClient field is deliberately absent: its derived Debug would print the header
        // map, `Authorization` included (query_client.sdd, `Must` « N'inclure AUCUN jeton… »).
        let mut d = f.debug_struct("QueryClient");
        d.field("base_url", &redacted_base_url(&self.config.base_url))
            .field("path_prefix", &self.config.path_prefix)
            .field("tenant", &self.config.tenant)
            .field("auth", &"<redacted>")
            .field("timeout", &self.config.timeout)
            .field("limits", &self.config.limits);
        d.finish_non_exhaustive()
    }
}

impl QueryClient {
    /// Builds the client from a host-provided configuration.
    ///
    /// # Errors
    ///
    /// [`QueryError::Other`] when `base_url` is not a valid absolute URL or `server_ca` is not
    /// readable PEM; authentication material is stored, not validated (it fails at first request,
    /// as [`vynil_core::http::RestClient`] contracts).
    pub fn new(config: QueryClientConfig) -> Result<Self, QueryError> {
        let parsed = url::Url::parse(&config.base_url)
            .map_err(|e| QueryError::Other(format!("QUERY-invalid base_url for query client: {e}")))?;
        let host = parsed.host_str().unwrap_or_default().to_string();
        if let Some(ca) = &config.server_ca {
            // Same pre-validation as vynil_core::http's `get_client` (rustls alone never validates
            // at the setter): PEM material with no valid section must fail here, at construction.
            use rustls_pki_types::{CertificateDer, pem::PemObject as _};
            let mut pem_section_ok = false;
            let mut pem_section_err = false;
            for section in CertificateDer::pem_slice_iter(ca.as_bytes()) {
                match section {
                    Ok(_) => pem_section_ok = true,
                    Err(_) => pem_section_err = true,
                }
            }
            if !pem_section_ok || pem_section_err {
                return Err(QueryError::Other(
                    "unreadable server CA: no valid PEM section".to_string(),
                ));
            }
        }
        let mut rest = RestClient::new(&config.base_url);
        if let Some(tenant) = &config.tenant {
            rest.add_header("X-Scope-OrgID", tenant);
        }
        match &config.auth {
            QueryAuth::None => {}
            QueryAuth::Bearer(token) => rest.add_header_bearer(token),
            QueryAuth::Basic { username, password } => rest.add_header_basic(username, password),
            QueryAuth::Mtls { cert_pem, key_pem } => rest.set_mtls(cert_pem, key_pem),
        }
        if let Some(ca) = &config.server_ca {
            rest.set_server_ca(ca);
        }
        Ok(Self {
            config: Arc::new(config),
            host,
            rest,
        })
    }

    /// Read-only view of the host-configured volume ceilings (`query_client.sdd`, `Exposes`,
    /// arbitration 2026-11-19 — the read-only face of « the host configures »). The connectors
    /// cap their own request parameters against it (Loki's `limit` onto `max_lines`,
    /// `loki.sdd`); the host may read back what it set. Deliberately no script-side equivalent:
    /// no Rhai surface of either connector ever exposes the configuration.
    #[must_use]
    pub fn limits(&self) -> &QueryLimits {
        &self.config.limits
    }

    /// Resolves the step of a range query: `"auto"` ( [`None`]) computes
    /// `max(1 s, ceil(duration / max_points))`; an explicit step finer than that is refused with
    /// [`QueryError::StepTooFine`] carrying the minimum accepted step — before any network call.
    ///
    /// # Errors
    ///
    /// [`QueryError::StepTooFine`] when the explicit step would yield more than `max_points`
    /// samples.
    pub fn resolve_step(&self, duration: Duration, step: Option<Duration>) -> Result<Duration, QueryError> {
        // `max(1 s, ceil(durée / max_points))`, arrondi à la seconde supérieure (query_client.sdd,
        // `Must` « Calculer le pas automatique »).
        let max_points = u64::try_from(self.config.limits.max_points.max(1)).unwrap_or(u64::MAX);
        let secs = duration.as_secs();
        let min_step = secs.div_ceil(max_points).max(1);
        match step {
            None => Ok(Duration::from_secs(min_step)),
            Some(explicit) => {
                let points = secs.div_ceil(explicit.as_secs().max(1));
                if points > max_points {
                    Err(QueryError::StepTooFine {
                        min_step_seconds: min_step,
                    })
                } else {
                    Ok(explicit)
                }
            }
        }
    }

    /// GETs `path` (relative to `base_url` + `path_prefix`) and reads the response envelope
    /// (`status` / `data.resultType` / `data.result`) as a STREAM: each result element is decoded
    /// by `decode` and collected; the read stops as soon as a ceiling is hit — the element ceiling
    /// (`limits.max_series`, applied by the kernel at its own gate, never brought by the caller —
    /// `query_client.sdd`, `Must` plafonds, amendment 2026-11-19) or `limits.max_bytes`.
    /// Everything FULLY read before the ceiling is returned with `truncated: true`; a partially
    /// read element is never returned. The memory stays bounded by the ceilings: the body is
    /// never loaded whole.
    ///
    /// The deadline of [`QueryClientConfig::timeout`] is absolute and posed before the send: it
    /// preempts the request (connection and response headers) and bounds every body chunk by the
    /// remaining budget, so a silent server answers [`QueryError::Timeout`] at the deadline.
    ///
    /// Without a host identity (`vynil_core::client_name_is_set` false), no request goes out at
    /// all: [`QueryError::Other`] names [`crate::set_client_name`] (`src/observability/query_client.sdd`,
    /// « Identité de l'hôte »).
    ///
    /// This is the generic hook the `prometheus` and `loki` connectors branch their shapes onto:
    /// `decode` is their per-element form mapper, free to fail with
    /// [`QueryError::NonFinite`] or any connector error.
    ///
    /// # Errors
    ///
    /// [`QueryError`] for typed query failures (status, deadline, transport, ceilings); transport
    /// failures of [`vynil_core::http::RestClient`] and of the [`vynil_core::rt`] bridge are
    /// classified ([`QueryError::Timeout`] / [`QueryError::Unreachable`]) or converted through
    /// [`From<vynil_core::Error>`] — never a raw error with its URL.
    pub fn stream_query<T>(
        &self,
        path: &str,
        mut decode: impl FnMut(&serde_json::Value) -> Result<T, QueryError>,
    ) -> Result<QueryOutcome<T>, QueryError> {
        // Sans runtime tokio courant, en tenir un pour toute la durée de l'appel
        // (`src/observability/query_client.sdd`, `Must` « Sans runtime tokio courant ») : `vynil_core::rt::block_on`
        // réutilise alors ce handle (multi-thread, un worker, `enable_all`) pour l'envoi ET chaque
        // morceau du corps, au lieu de bâtir un runtime `current_thread` temporaire par morceau —
        // dont le reactor est déjà tombé quand le corps est lu (« there is no reactor running »).
        // Un runtime déjà courant (hôte, tests `flavor = "multi_thread"`) laisse tout inchangé :
        // `try_current` réussit et rien n'est construit. Échec de construction = `QueryError::Other`.
        let owned_runtime = if tokio::runtime::Handle::try_current().is_ok() {
            None
        } else {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .map_err(|e| {
                    QueryError::Other(format!(
                        "query_client: cannot build the tokio runtime for stream_query: {e}"
                    ))
                })?;
            Some(rt)
        };
        // Le garde d'entrée est déposé AVANT le runtime (ordre de déclaration inverse) : tout
        // l'appel — envoi et morceaux du corps — tourne sous `rt.enter()`, et le runtime n'est
        // éteint qu'une fois l'appel entièrement rendu.
        let _entered = owned_runtime.as_ref().map(|rt| rt.enter());
        // Identité de l'hôte (`src/observability/query_client.sdd`, « Identité de l'hôte ») : `vynil-core`
        // panique si une requête part avant `set_client_name`. Toute requête réelle vérifie
        // d'abord le nom posé et rend sinon l'erreur typée nommant la fonction à appeler —
        // sans panique et sans requête reçue.
        if !vynil_core::client_name_is_set() {
            return Err(QueryError::Other(
                "query_client: host identity not configured — call set_client_name(...) before any query request"
                    .to_string(),
            ));
        }
        let full = self.request_path(path);
        let started = Instant::now();
        let timeout = self.config.timeout;
        let mut rest = self.rest.clone();
        // L'échéance ABSOLUE est posée avant l'envoi (`query_client.sdd`, `Must` délai) : la
        // connexion et l'attente des en-têtes de réponse sont préemptées, un serveur muet rend
        // `Timeout` à l'échéance et non au bout du délai non configurable de `RestClient`. Le
        // futur `tokio::time::timeout` se construit DANS le bloc async du pont `vynil_core::rt` :
        // construit hors runtime, il panique.
        let mut response = match vynil_core::rt::block_on(async {
            tokio::time::timeout(timeout, rest.http_get_async(&full)).await
        }) {
            Ok(Ok(Ok(response))) => response,
            // Échec du client (connexion refusée, TLS, source injoignable) : classé par sa source.
            Ok(Ok(Err(http))) => return Err(self.classify_transport(http, &full)),
            // Échéance atteinte pendant l'envoi : main rendue ici, la requête abandonnée.
            Ok(Err(_elapsed)) => return Err(self.timeout_error(&full)),
            // Erreur du pont `vynil_core::rt::block_on`, classée comme un échec de transport.
            Err(bridge) => return Err(self.classify_transport(bridge, &full)),
        };
        if deadline_elapsed(started, timeout) {
            return Err(self.timeout_error(&full));
        }
        let status = response.status().as_u16();
        if !(200..=299).contains(&status) {
            return Err(self.status_error(&mut response, &full, started, status));
        }
        let state = StreamState::new();
        {
            let mut reader = ChunkReader {
                started,
                timeout,
                max_bytes: self.config.limits.max_bytes,
                delivered: 0,
                state: state.clone(),
                host: self.host.clone(),
                path: error_path(&full),
                pending: VecDeque::new(),
                done: false,
                resp: &mut response,
            };
            let de_result = serde_json::Deserializer::from_reader(&mut reader)
                .deserialize_any(EnvelopeSeed(state.clone(), self.config.limits.max_series));
            // Un échec de parsing qui n'est signalé par aucun plafond ni aucune erreur marquée
            // est une réponse de forme inattendue, jamais une panique (Handles de la spec).
            if de_result.is_err() && !state.with(|s| s.signalled()) {
                state.with(|s| s.bad_shape = Some("response body is not conforming JSON".to_string()));
            }
        }
        let s = state.take();
        if let Some(e) = s.pending {
            return Err(e);
        }
        if s.stop == Some(StopReason::TimedOut) {
            return Err(self.timeout_error(&full));
        }
        if s.status.as_deref() == Some("error") {
            // Seul `bad_data` est un `errorType` CONNU du noyau ; tout autre (ou absent) est une
            // réponse de forme inattendue (Handles de la spec).
            if s.error_type.as_deref() == Some("bad_data") {
                return Err(QueryError::Syntax(
                    s.error_msg.unwrap_or_else(|| "no error message".to_string()),
                ));
            }
            return Err(QueryError::BadResponse(format!(
                "status \"error\"{}",
                s.error_type.map_or_default(|t| format!(", errorType {t:?}"))
            )));
        }
        if let Some(reason) = s.bad_shape {
            return Err(QueryError::BadResponse(reason));
        }
        if !s.result_seen {
            return Err(QueryError::BadResponse(
                "no data.result array in a success envelope".to_string(),
            ));
        }
        if s.stop == Some(StopReason::ByteCeiling) && s.items.is_empty() {
            // Le plafond d'octets est atteint avant le PREMIER élément complet : TooLarge, pas
            // une troncature vide (`Must` « L'erreur typée TooLarge ne sert que si… »).
            return Err(QueryError::TooLarge);
        }
        let truncated = matches!(s.stop, Some(StopReason::ByteCeiling | StopReason::ElementCeiling));
        let mut items = Vec::with_capacity(s.items.len());
        for item in &s.items {
            items.push(decode(item)?);
        }
        Ok(QueryOutcome {
            items,
            truncated,
            result_type: s.result_type,
        })
    }

    /// Maps a transport failure of [`vynil_core::http::RestClient`] or of the [`vynil_core::rt`]
    /// bridge onto the typed query errors: timeout → [`QueryError::Timeout`], anything else
    /// connect-level → [`QueryError::Unreachable`], any other `vynil-core` error →
    /// [`From<vynil_core::Error>`].
    fn classify_transport(&self, e: vynil_core::Error, full: &str) -> QueryError {
        if let vynil_core::Error::ReqwestError(re) = &e {
            let (host, path) = (self.host.clone(), error_path(full));
            return if re.is_timeout() {
                QueryError::Timeout { host, path }
            } else {
                QueryError::Unreachable { host, path }
            };
        }
        QueryError::from(e)
    }

    fn timeout_error(&self, full: &str) -> QueryError {
        QueryError::Timeout {
            host: self.host.clone(),
            path: error_path(full),
        }
    }

    /// Typed failure for a non-2xx status. Only the 400 body is read, and only up to the byte
    /// ceiling (it is a short error envelope, never a result stream).
    fn status_error(
        &self,
        resp: &mut reqwest::Response,
        full: &str,
        started: Instant,
        status: u16,
    ) -> QueryError {
        match status {
            401 | 403 => QueryError::Unauthorized,
            429 => QueryError::RateLimited {
                retry_after: retry_after(resp),
            },
            400 => match self.read_capped(resp, started, full) {
                Ok(body) => syntax_error_from_body(&body),
                Err(e) => e,
            },
            other => QueryError::BadResponse(format!("server returned HTTP {other}")),
        }
    }

    /// Reads a short error body through the same bounded chunk reader (ceiling and deadline
    /// apply); the ceiling merely stops the read, what arrived is kept.
    fn read_capped(
        &self,
        resp: &mut reqwest::Response,
        started: Instant,
        full: &str,
    ) -> Result<String, QueryError> {
        let state = StreamState::new();
        let mut reader = ChunkReader {
            started,
            timeout: self.config.timeout,
            max_bytes: self.config.limits.max_bytes,
            delivered: 0,
            state: state.clone(),
            host: self.host.clone(),
            path: error_path(full),
            pending: VecDeque::new(),
            done: false,
            resp,
        };
        let mut sink = Vec::new();
        // L'erreur du reader est un signal d'état (plafond, délai, transport) : l'état décide.
        let _ = reader.read_to_end(&mut sink);
        let s = state.take();
        if let Some(e) = s.pending {
            return Err(e);
        }
        if s.stop == Some(StopReason::TimedOut) {
            return Err(self.timeout_error(full));
        }
        Ok(String::from_utf8_lossy(&sink).into_owned())
    }

    /// Full request path: `path_prefix` + `/` + `path`, without doubled slashes and without a
    /// leading slash ([`vynil_core::http::RestClient`] concatenates `baseurl` + `/` + path
    /// literally).
    fn request_path(&self, path: &str) -> String {
        let prefix = self.config.path_prefix.trim_matches('/');
        let path = path.trim_start_matches('/');
        if prefix.is_empty() {
            path.to_string()
        } else {
            format!("{prefix}/{path}")
        }
    }
}

/// Le `path` porté par [`QueryError::Timeout`] et [`QueryError::Unreachable`]
/// (`src/observability/query_client.sdd`, `Must` « Le `path` de `Timeout` et `Unreachable` ne porte ni query ni
/// fragment (la requête `PromQL` ou `LogQL` n'y figure pas), et commence par `/`. Écart voulu avec
/// l'origine ») : le chemin de requête privé de sa query et de son fragment — une requête (qui peut
/// porter un jeton) ne figure jamais dans une erreur — toujours précédé d'un `/`. Calculé en ce
/// seul endroit et utilisé partout, `ChunkReader` compris.
fn error_path(full: &str) -> String {
    let end = full.find(['?', '#']).unwrap_or(full.len());
    format!("/{}", &full[..end])
}

// ── Lecture en flux : la réponse n'est jamais chargée entière ─────────────────────
//
// Un `Read` qui tire les morceaux du corps un par un (un `vynil_core::rt::block_on` par morceau,
// même motif que la lecture différée de `vynil_core::http`), plafonnés en octets et bornés par le
// délai courant ; `serde_json` désérialise DESSUS en flux, et les graines serde descendent
// l'enveloppe `status` / `data.resultType` / `data.result` jusqu'au tableau d'éléments, où le
// plafond d'éléments arrête la visite. Ce qui est COMPLÈTEMENT lu avant un plafond est rendu.

/// Shared, mutable state of one streaming read (reader and serde seeds communicate through it).
#[derive(Clone)]
struct StreamState(Rc<RefCell<StateInner>>);

/// Why a streaming read stopped (first reason wins); `None` means the read ran to completion.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StopReason {
    /// The request deadline elapsed mid-read.
    TimedOut,
    /// The byte ceiling was reached.
    ByteCeiling,
    /// The element ceiling was reached before reading the next element.
    ElementCeiling,
}

#[derive(Default)]
struct StateInner {
    stop: Option<StopReason>,
    items: Vec<serde_json::Value>,
    status: Option<String>,
    error_type: Option<String>,
    error_msg: Option<String>,
    result_type: Option<String>,
    result_seen: bool,
    bad_shape: Option<String>,
    pending: Option<QueryError>,
}

impl StateInner {
    /// True when the serde abort is explained by a ceiling or a marked error, false when it is
    /// an actual parse failure (→ `BadResponse`).
    fn signalled(&self) -> bool {
        self.stop.is_some() || self.bad_shape.is_some() || self.pending.is_some()
    }
}

impl StreamState {
    fn new() -> Self {
        Self(Rc::new(RefCell::new(StateInner::default())))
    }

    fn with<R>(&self, f: impl FnOnce(&mut StateInner) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }

    fn take(&self) -> StateInner {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

/// Absolute-deadline check shared by the connect and read phases.
fn deadline_elapsed(started: Instant, timeout: Duration) -> bool {
    Instant::now().saturating_duration_since(started) >= timeout
}

/// Pulls response chunks one at a time through `vynil_core::rt::block_on`. Bytes are counted as
/// DELIVERED TO THE PARSER: when a fetch would cross the byte ceiling, only the room left is
/// kept (the rest of that chunk is discarded — the stream aborts at that point anyway) and the
/// next read signals the ceiling. Memory never exceeds the ceiling by more than the transient
/// fetch itself.
struct ChunkReader<'a> {
    started: Instant,
    timeout: Duration,
    max_bytes: usize,
    delivered: usize,
    state: StreamState,
    host: String,
    path: String,
    pending: VecDeque<u8>,
    done: bool,
    resp: &'a mut reqwest::Response,
}

impl io::Read for ChunkReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(byte) = self.pending.pop_front() {
            // `buf` est garanti non vide par le retour anticipé en tête de fonction :
            // `first_mut` ne peut pas rendre `None` (harnais `indexing_slicing`, sans panique).
            if let Some(first) = buf.first_mut() {
                *first = byte;
            }
            return Ok(1);
        }
        if self.done {
            return Ok(0);
        }
        let Some(remaining) = self
            .timeout
            .checked_sub(Instant::now().saturating_duration_since(self.started))
        else {
            self.state.with(|s| {
                s.stop.get_or_insert(StopReason::TimedOut);
            });
            return Err(io::Error::new(io::ErrorKind::TimedOut, "query deadline elapsed"));
        };
        if self.delivered >= self.max_bytes {
            self.state.with(|s| {
                s.stop.get_or_insert(StopReason::ByteCeiling);
            });
            return Err(io::Error::other("query byte ceiling reached"));
        }
        let room = self.max_bytes.wrapping_sub(self.delivered);
        let next = match vynil_core::rt::block_on(tokio::time::timeout(remaining, self.resp.chunk())) {
            Ok(Ok(Ok(Some(chunk)))) => Some(chunk),
            Ok(Ok(Ok(None))) => None,
            Ok(Ok(Err(e))) => {
                // Échec du client sur un morceau du corps (connexion coupée, source
                // injoignable) : classé par sa source, comme `classify_transport`. L'URL n'est
                // jamais portée : seules l'hôte et le chemin le sont.
                let typed = if e.is_timeout() {
                    QueryError::Timeout {
                        host: self.host.clone(),
                        path: self.path.clone(),
                    }
                } else {
                    QueryError::Unreachable {
                        host: self.host.clone(),
                        path: self.path.clone(),
                    }
                };
                let msg = typed.to_string();
                self.state.with(|s| s.pending = Some(typed));
                return Err(io::Error::other(msg));
            }
            Ok(Err(_elapsed)) => {
                self.state.with(|s| {
                    s.stop.get_or_insert(StopReason::TimedOut);
                });
                return Err(io::Error::new(io::ErrorKind::TimedOut, "query deadline elapsed"));
            }
            Err(e) => {
                // Erreur du pont `vynil_core::rt::block_on` (runtime refusé, annulation du jeton) :
                // portée typée par la conversion, l'état décide.
                let typed = QueryError::from(e);
                let msg = typed.to_string();
                self.state.with(|s| s.pending = Some(typed));
                return Err(io::Error::other(msg));
            }
        };
        let Some(chunk) = next else {
            self.done = true;
            return Ok(0);
        };
        // On ne garde que la place laissée par le plafond : le surplus d'un morceau qui le
        // franchit est abandonné, la lecture s'arrête au prochain appel.
        let keep = room.min(chunk.len());
        self.delivered = self.delivered.wrapping_add(keep);
        self.pending.extend(chunk.iter().take(keep).copied());
        match self.pending.pop_front() {
            Some(byte) => {
                // `buf` est garanti non vide en tête de fonction (retour anticipé).
                if let Some(first) = buf.first_mut() {
                    *first = byte;
                }
                Ok(1)
            }
            None => Ok(0),
        }
    }
}

/// Visitor over the response envelope: `status` / `errorType` / `error` collected, `data`
/// descended into. Anything that is not an object envelope is a `BadResponse` signal.
struct EnvelopeSeed(StreamState, usize);

impl<'de> Visitor<'de> for EnvelopeSeed {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a query response envelope object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "status" => {
                    let v = map.next_value::<String>()?;
                    self.0.with(|s| s.status = Some(v));
                }
                "errorType" => {
                    let v = map.next_value::<Option<String>>()?;
                    self.0.with(|s| s.error_type = v);
                }
                "error" => {
                    let v = map.next_value::<Option<String>>()?;
                    self.0.with(|s| s.error_msg = v);
                }
                "data" => map.next_value_seed(DataSeed(self.0.clone(), self.1))?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<(), A::Error> {
        let _ = seq;
        self.0
            .with(|s| s.bad_shape = Some("expected a JSON object envelope".to_string()));
        Err(serde::de::Error::invalid_type(serde::de::Unexpected::Seq, &self))
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<(), E> {
        let excerpt: String = v.chars().take(80).collect();
        self.0
            .with(|s| s.bad_shape = Some(format!("expected a JSON object, found text {excerpt:?}")));
        Err(serde::de::Error::invalid_type(
            serde::de::Unexpected::Str(v),
            &self,
        ))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        self.0
            .with(|s| s.bad_shape = Some("expected a JSON object, found null".to_string()));
        Err(serde::de::Error::invalid_type(serde::de::Unexpected::Unit, &self))
    }
}

/// Visitor over `data`: `resultType` collected, `result` descended into as a stream.
struct DataSeed(StreamState, usize);

impl<'de> DeserializeSeed<'de> for DataSeed {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for DataSeed {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a data object with a result array")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "resultType" => {
                    let v = map.next_value::<String>()?;
                    self.0.with(|s| s.result_type = Some(v));
                }
                "result" => map.next_value_seed(ResultSeed {
                    state: self.0.clone(),
                    max_series: self.1,
                })?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<(), A::Error> {
        let _ = seq;
        self.0
            .with(|s| s.bad_shape = Some("`data` is not an object".to_string()));
        Err(serde::de::Error::invalid_type(serde::de::Unexpected::Seq, &self))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        self.0.with(|s| s.bad_shape = Some("`data` is null".to_string()));
        Err(serde::de::Error::invalid_type(serde::de::Unexpected::Unit, &self))
    }
}

/// Visitor over `data.result`: elements are collected one by one, and the element ceiling
/// (`limits.max_series`, brought down from the host config by [`QueryClient::stream_query`], not
/// by the caller) stops the walk — never mid-element, since the check happens before each element
/// is read.
struct ResultSeed {
    state: StreamState,
    max_series: usize,
}

impl<'de> DeserializeSeed<'de> for ResultSeed {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ResultSeed {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the result array")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        self.state.with(|s| s.result_seen = true);
        loop {
            if self.state.with(|s| s.items.len() >= self.max_series) {
                self.state.with(|s| {
                    s.stop.get_or_insert(StopReason::ElementCeiling);
                });
                return Ok(());
            }
            match seq.next_element::<serde_json::Value>()? {
                Some(item) => self.state.with(|s| s.items.push(item)),
                None => return Ok(()),
            }
        }
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<(), E> {
        let excerpt: String = v.chars().take(80).collect();
        self.state
            .with(|s| s.bad_shape = Some(format!("`result` is text {excerpt:?}")));
        Err(serde::de::Error::invalid_type(
            serde::de::Unexpected::Str(v),
            &self,
        ))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        self.state
            .with(|s| s.bad_shape = Some("`result` is null".to_string()));
        Err(serde::de::Error::invalid_type(serde::de::Unexpected::Unit, &self))
    }
}

/// Runs a synchronous kernel job on the blocking pool, off the async runtime (`query_client.sdd`,
/// « Pont async des clients Rust »). The kernel keeps its contract, ceilings and locks unchanged;
/// the job is a clone of the client moved in, so it is `Send` and `'static`.
///
/// A panic of the job, or its cancellation, is converted to [`QueryError::Other`] — it is never
/// propagated as a panic, and the runtime stays usable.
///
/// Limit: under a `current_thread` runtime the kernel's `vynil_core::rt::block_on` refuses
/// explicitly (`requires a multi-thread tokio runtime`); that error comes back unchanged, without
/// a panic.
///
/// # Errors
///
/// Whatever the job returns, or [`QueryError::Other`] when the job panicked or was cancelled.
#[cfg(any(feature = "prometheus", feature = "loki"))]
pub(crate) async fn run_blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, QueryError> + Send + 'static,
) -> Result<T, QueryError> {
    match tokio::task::spawn_blocking(job).await {
        Ok(result) => result,
        Err(join) => Err(QueryError::Other(format!("query job did not complete: {join}"))),
    }
}

/// A 400 body: the server's message is preserved — as the `error` field when the body is a
/// conforming envelope, as raw text otherwise.
fn syntax_error_from_body(body: &str) -> QueryError {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => match v.get("error").and_then(serde_json::Value::as_str) {
            Some(msg) => QueryError::Syntax(msg.to_string()),
            None => QueryError::BadResponse("HTTP 400 without an error message".to_string()),
        },
        Err(_) => QueryError::Syntax(body.to_string()),
    }
}

/// `Retry-After` parsed as delta-seconds; HTTP-date form (and anything unparseable) → `None`.
fn retry_after(resp: &reqwest::Response) -> Option<Duration> {
    resp.headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::{MockServer, prelude::GET};

    const SECRET: &str = "s3cr3t";

    fn base_config(port: u16) -> QueryClientConfig {
        QueryClientConfig {
            base_url: format!("http://127.0.0.1:{port}"),
            ..QueryClientConfig::default()
        }
    }

    /// Un élément de résultat d'une taille d'environ 200 octets, tel que Prometheus le sert
    /// (`matrix`) : `decode` exige un `metric` objet ET `values` de 5 points pour le compter.
    fn element(i: usize) -> serde_json::Value {
        serde_json::json!({
            "metric": { "__name__": "m", "instance": format!("host-{i:05}") },
            "values": [
                [1_700_000_000_u64, "1.0"],
                [1_700_000_060_u64, "2.0"],
                [1_700_000_120_u64, "3.0"],
                [1_700_000_180_u64, "4.0"],
                [1_700_000_240_u64, "5.0"]
            ]
        })
    }

    fn envelope(items: &[serde_json::Value]) -> serde_json::Value {
        serde_json::json!({
            "status": "success",
            "data": { "resultType": "matrix", "result": items }
        })
    }

    fn ok_elements(n: usize) -> Vec<serde_json::Value> {
        (0..n).map(element).collect()
    }

    /// Le hook de forme des tests : compte les éléments et n'en rend un que COMPLÈT.
    fn complete_matrix_element(v: &serde_json::Value) -> Result<serde_json::Value, QueryError> {
        let complete = v.get("metric").is_some_and(serde_json::Value::is_object)
            && v.get("values")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|a| a.len() == 5);
        if complete {
            Ok(v.clone())
        } else {
            Err(QueryError::Other("élément rendu à moitié".to_string()))
        }
    }

    fn no_network_client() -> QueryClient {
        // Port 127.0.0.1:1 : si une requête partait, elle échouerait `Unreachable`, jamais
        // l'erreur attendue — le verrou « sans requête réseau » du Scenario.
        QueryClient::new(base_config(1)).expect("config valide")
    }

    fn element_bytes() -> usize {
        // Taille sérialisée d'un élément de référence, pour raisonner mémoire bornée.
        serde_json::to_string(&element(0)).unwrap().len()
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « plage dépassant le plafond de points »
    // ══════════════════════════════════════════════════════════════════════

    #[test]
    fn auto_step_fits_within_max_points() {
        // max_points = 1000, plage de 7 jours, pas « auto » : le pas calculé tient en 1000
        // points au plus, arrondi à la seconde supérieure, au moins 1 s.
        let mut cfg = base_config(1);
        cfg.limits.max_points = 1000;
        let client = QueryClient::new(cfg).expect("config valide");
        let week = Duration::from_hours(24 * 7);
        let step = client
            .resolve_step(week, None)
            .expect("le pas auto ne se refuse jamais");
        // 604800 s / 1000 points → ceil = 605 s, jamais moins, jamais davantage de points.
        assert_eq!(step, Duration::from_secs(605), "max(1 s, ceil(durée/max_points))");
        let points = week.as_secs().div_ceil(step.as_secs().max(1));
        assert!(
            points <= 1000,
            "le pas auto tient la plage sous max_points, rendu : {points}"
        );
    }

    #[test]
    fn explicit_step_too_fine_is_refused_with_minimum_before_network() {
        // Même plage, pas explicite 15 s : StepTooFine portant le pas minimal (605 s), sans
        // requête réseau — le client est pourtant pointé vers une adresse vivable.
        let mut cfg = base_config(1);
        cfg.limits.max_points = 1000;
        let client = QueryClient::new(cfg).expect("config valide");
        let week = Duration::from_hours(24 * 7);
        let err = client
            .resolve_step(week, Some(Duration::from_secs(15)))
            .expect_err("15 s sur 7 jours dépasse 1000 points : refus avant réseau");
        match err {
            QueryError::StepTooFine { min_step_seconds } => {
                assert_eq!(min_step_seconds, 605, "le pas minimal accepté est rendu");
            }
            other => panic!("StepTooFine attendu, rendu : {other:?}"),
        }
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « réponse au-dessus du plafond d'octets »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn byte_ceiling_truncates_without_loading_everything() {
        // Réponse de plusieurs mégaoctets (30 000 éléments ≈ 6 Mo), max_bytes = 1 MiB : les
        // éléments complets lus avant le plafond sont rendus avec truncated: true, la lecture
        // s'arrête, et la mémoire reste bornée par le plafond (pas de chargement intégral).
        const MAX_BYTES: usize = 1024 * 1024;
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        let total = 30_000_usize;
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).json_body(envelope(&ok_elements(total)));
        });
        let mut cfg = base_config(server.port());
        cfg.timeout = Duration::from_secs(30);
        cfg.limits.max_bytes = MAX_BYTES;
        // Le verrou porte sur le plafond d'octets : max_series est posé au-dessus du nombre servi
        // pour que la troncature vienne des octets, pas d'éléments (amendement 2026-11-19 : le
        // plafond de séries est désormais appliqué par le noyau).
        cfg.limits.max_series = total;
        let client = QueryClient::new(cfg).expect("config valide");
        let out = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect("un plafond atteint en éléments complets est une troncature, pas une erreur");
        assert!(out.truncated, "au-dessus du plafond d'octets, truncated: true");
        assert!(
            !out.items.is_empty(),
            "les éléments complets lus avant le plafond sont rendus"
        );
        assert!(
            out.items.len() < total / 4,
            "la lecture s'arrête au plafond : {} éléments rendus sur {total} servis, mémoire \
             ≈ {} Ko pour un plafond de 1 MiB — un chargement intégral rougit ici",
            out.items.len(),
            out.items.len() * element_bytes() / 1024
        );
        // Mémoire bornée par le plafond : les éléments rendus eux-mêmes ne peuvent excéder
        // le plafond d'une marge constante (ils ont été lus dans la limite).
        assert!(
            out.items.len() * element_bytes() <= MAX_BYTES * 2,
            "la mémoire rendue reste bornée par le plafond : {} éléments de {} octets",
            out.items.len(),
            element_bytes()
        );
        // Pas d'assertion sur result_type ici : sur un flux tronqué, il dépend de la position
        // de la clé avant le plafond ; son verrou est le test nominal à parsing complet.
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn first_element_above_byte_ceiling_is_too_large() {
        // Si même le PREMIER élément dépasse le plafond, l'erreur est TooLarge (et non une
        // troncature vide).
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        let blob = "a".repeat(2 * 1024 * 1024);
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).json_body(envelope(&[serde_json::json!({
                "metric": { "blob": blob },
                "values": [[1_700_000_000_u64, "1.0"]]
            })]));
        });
        let mut cfg = base_config(server.port());
        cfg.limits.max_bytes = 1024 * 1024;
        let client = QueryClient::new(cfg).expect("config valide");
        let err = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("un premier élément au-dessus du plafond ne se troncature pas");
        assert!(
            matches!(err, QueryError::TooLarge),
            "TooLarge attendu, rendu : {err:?}"
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « configuration sans authentification »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn tenant_only_config_sends_orgid_without_authorization() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        // Verrou par matcher : si l'en-tête reçu ne convient pas, le mock ne compte pas.
        let m = server.mock(|when, then| {
            when.method(GET)
                .path("/api/v1/query")
                .is_true(|req: &httpmock::HttpMockRequest| {
                    req.headers_vec()
                        .iter()
                        .any(|(k, v)| k.eq_ignore_ascii_case("X-Scope-OrgID") && v == "tenant-a")
                        && !req
                            .headers_vec()
                            .iter()
                            .any(|(k, _)| k.eq_ignore_ascii_case("Authorization"))
                });
            then.status(200).json_body(envelope(&ok_elements(2)));
        });
        let mut cfg = base_config(server.port());
        cfg.tenant = Some("tenant-a".to_string());
        cfg.auth = QueryAuth::None;
        let client = QueryClient::new(cfg).expect("config valide");
        let out = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect("requête nominale tenant-seul");
        assert_eq!(out.items.len(), 2);
        assert_eq!(
            out.result_type.as_deref(),
            Some("matrix"),
            "resultType lu à parsing complet"
        );
        assert!(!out.truncated, "sous les plafonds, pas de troncature");
        m.assert_calls(1);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « le jeton ne sort dans aucune sortie »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn bearer_token_never_leaks_into_debug_or_errors() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).json_body(envelope(&ok_elements(1)));
        });
        let failure = MockServer::start();
        failure.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(401);
        });
        let mut cfg = base_config(server.port());
        cfg.auth = QueryAuth::Bearer(SECRET.to_string());
        let client = QueryClient::new(cfg.clone()).expect("config valide");
        // Succès : Debug de la config et du client.
        assert!(
            !format!("{cfg:?}").contains(SECRET),
            "le Debug de la config masque le jeton"
        );
        assert!(
            !format!("{client:?}").contains(SECRET),
            "le Debug du client masque le jeton"
        );
        let out = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect("succès avec jeton");
        assert_eq!(out.items.len(), 1);
        // Échec : l'erreur typée rendue par une requête authentifiée.
        let mut bad = base_config(failure.port());
        bad.auth = QueryAuth::Bearer(SECRET.to_string());
        let bad = QueryClient::new(bad).expect("config valide");
        let err = bad
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("401 → Unauthorized");
        assert!(
            !err.to_string().contains(SECRET),
            "le message d'erreur ne porte pas le jeton"
        );
        assert!(
            !format!("{err:?}").contains(SECRET),
            "le Debug d'erreur ne porte pas le jeton"
        );
        // Chaque variante de QueryError : Display à code stable, Debug sans jeton.
        let cases: Vec<(QueryError, &str)> = vec![
            (
                QueryError::Timeout {
                    host: "h".into(),
                    path: "/p".into(),
                },
                "QUERY-001",
            ),
            (QueryError::Syntax("bad expression".into()), "QUERY-002"),
            (
                QueryError::RateLimited {
                    retry_after: Some(Duration::from_secs(2)),
                },
                "QUERY-003",
            ),
            (QueryError::Unauthorized, "QUERY-004"),
            (QueryError::TooLarge, "QUERY-005"),
            (
                QueryError::StepTooFine {
                    min_step_seconds: 605,
                },
                "QUERY-006",
            ),
            (QueryError::NonFinite, "QUERY-007"),
            (
                QueryError::Unreachable {
                    host: "h".into(),
                    path: "/p".into(),
                },
                "QUERY-008",
            ),
            (QueryError::BadResponse("not json".into()), "QUERY-009"),
        ];
        for (rank, (e, code)) in cases.iter().enumerate() {
            assert!(
                e.to_string().starts_with(code),
                "Display {code} attendu en rang {rank}, rendu : {e}"
            );
            assert!(
                !format!("{e:?}").contains(SECRET),
                "aucun jeton dans le Debug de {code}"
            );
        }
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « base_url à identifiants jamais affichée »
    // ══════════════════════════════════════════════════════════════════════

    #[test]
    fn base_url_with_credentials_is_never_shown() {
        // Given une config de `base_url` `http://u:s3cr3t@h/?token=t0k`
        let cfg = QueryClientConfig {
            base_url: "http://u:s3cr3t@h/?token=t0k".to_string(),
            ..QueryClientConfig::default()
        };
        let client = QueryClient::new(cfg.clone()).expect("config valide");
        // When son `Debug` et celui du client sont rendus
        let shown = format!("{cfg:?} {client:?}");
        // Then ni `s3cr3t` ni `t0k` n'apparaît — et la base_url reste AFFICHÉE sans userinfo
        // ni query (Must « Debug de QueryClientConfig » : une URL à identifiants n'est jamais
        // recopiée, mais l'hôte doit rester visible).
        assert!(
            !shown.contains("s3cr3t"),
            "le userinfo n'est pas recopié dans le Debug : {shown}"
        );
        assert!(
            !shown.contains("t0k"),
            "la query n'est pas recopiée dans le Debug : {shown}"
        );
        assert!(
            shown.contains("http://h"),
            "la base_url est affichée sans userinfo ni query : {shown}"
        );
    }

    #[test]
    fn base_url_without_host_or_outside_http_is_unreadable() {
        // Given une `base_url` sans schéma `admin:s3cr3t@mimir:9090`, donc sans hôte, ou d'un
        // schéma autre que http(s) : `admin:s3cr3t@mimir:9090` se parse avec le schéma "admin"
        // et AUCUN hôte — le credential traîne dans la portion chemin ; `ftp://…` porte un
        // schéma autre que http(s).
        for raw in ["admin:s3cr3t@mimir:9090", "ftp://u:s3cr3t@h:21/x"] {
            let cfg = QueryClientConfig {
                base_url: raw.to_string(),
                ..QueryClientConfig::default()
            };
            let client = QueryClient::new(cfg.clone()).expect("URL parseable par le noyau");
            // When son `Debug` et celui du client sont rendus
            let shown = format!("{cfg:?} {client:?}");
            // Then le `Debug` rend `<unreadable base_url>` et ne recopie rien
            assert!(
                shown.contains("<unreadable base_url>"),
                "base_url sans hôte ou hors http(s) signalée illisible : {shown}"
            );
            assert!(
                !shown.contains("s3cr3t"),
                "aucun identifiant recopié pour {raw:?} : {shown}"
            );
        }
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « une annulation reste typée »
    // ══════════════════════════════════════════════════════════════════════

    #[test]
    fn cancellation_stays_typed() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let token = vynil_core::cancel::CancelToken::new();
        token.cancel();
        // Aucun serveur : le jeton est déjà annulé à l'entrée, `rt::block_on` rend
        // `Error::Cancelled` avant tout poll — le client vise une adresse inutilisable
        // de toute façon.
        let client = no_network_client();
        let err = vynil_core::cancel::scope(&token, || {
            client.stream_query("api/v1/query", complete_matrix_element)
        })
        .expect_err("jeton annulé : stream_query échoue");
        assert!(
            matches!(err, QueryError::Cancelled),
            "Cancelled attendu, rendu : {err:?}"
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « erreurs typées »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn server_400_is_syntax_with_the_server_message_preserved() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(400).json_body(serde_json::json!({
                "status": "error",
                "errorType": "bad_data",
                "error": "invalid syntax at char 12"
            }));
        });
        let client = QueryClient::new(base_config(server.port())).expect("config valide");
        let err = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("400 typé");
        match err {
            QueryError::Syntax(msg) => {
                assert_eq!(
                    msg, "invalid syntax at char 12",
                    "le message du serveur est conservé"
                );
            }
            other => panic!("Syntax attendu, rendu : {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn server_429_is_rate_limited_with_retry_after() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(429).header("Retry-After", "2");
        });
        let client = QueryClient::new(base_config(server.port())).expect("config valide");
        let err = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("429 typé");
        match err {
            QueryError::RateLimited { retry_after } => {
                assert_eq!(retry_after, Some(Duration::from_secs(2)), "Retry-After: 2 s");
            }
            other => panic!("RateLimited attendu, rendu : {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn server_401_is_unauthorized() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(401);
        });
        let client = QueryClient::new(base_config(server.port())).expect("config valide");
        let err = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("401 typé");
        assert!(
            matches!(err, QueryError::Unauthorized),
            "Unauthorized attendu, rendu : {err:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn silent_server_is_timeout() {
        // « un autre qui ne répond pas » : le serveur diffère sa réponse bien au-delà du délai.
        // Le Scenario « serveur qui ne répond pas, main rendue à l'échéance » exige en plus que
        // l'appel RENDE la main à l'échéance : le délai préempte l'envoi, il ne reclasse pas le
        // retour du délai non configurable de `vynil_core::http::RestClient`.
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.delay(Duration::from_secs(5))
                .status(200)
                .json_body(envelope(&ok_elements(1)));
        });
        let mut cfg = base_config(server.port());
        cfg.timeout = Duration::from_millis(400);
        let client = QueryClient::new(cfg).expect("config valide");
        let started = Instant::now();
        let err = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("le délai couvre la requête");
        let elapsed = started.elapsed();
        assert!(
            matches!(err, QueryError::Timeout { .. }),
            "Timeout attendu, rendu : {err:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "la main doit être rendue à l'échéance, pas au bout du différé serveur de 5 s : \
             {} ms écoulées pour un délai de 400 ms",
            elapsed.as_millis()
        );
    }

    #[test]
    fn unreachable_address_is_unreachable() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let client = no_network_client();
        let err = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("source injoignable");
        assert!(
            matches!(err, QueryError::Unreachable { .. }),
            "Unreachable attendu, rendu : {err:?}"
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « préfixe Mimir et Prometheus nu »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn path_prefix_mimir_vs_bare_prometheus() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        let mimir = server.mock(|when, then| {
            when.method(GET).path("/prometheus/api/v1/query");
            then.status(200).json_body(envelope(&ok_elements(1)));
        });
        let bare = server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).json_body(envelope(&ok_elements(1)));
        });
        let mut cfg = base_config(server.port());
        cfg.path_prefix = "/prometheus".to_string();
        QueryClient::new(cfg)
            .expect("config valide")
            .stream_query("api/v1/query", complete_matrix_element)
            .expect("préfixe Mimir");
        QueryClient::new(base_config(server.port()))
            .expect("config valide")
            .stream_query("api/v1/query", complete_matrix_element)
            .expect("préfixe vide");
        mimir.assert_calls(1);
        bare.assert_calls(1);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Verrous des Must/Handles qui ne portent pas de Scenario propre
    // ══════════════════════════════════════════════════════════════════════

    #[test]
    fn default_limits_are_finite() {
        // Aucun plafond « illimité » implicite (Must « Tenir les plafonds »).
        let l = QueryLimits::default();
        assert!(l.max_series > 0 && l.max_points > 0 && l.max_lines > 0);
        assert!(l.max_bytes > 0 && l.max_bytes < usize::MAX / 2);
    }

    #[test]
    fn limits_view_reflects_the_host_config() {
        // Exposes (arbitrage 2026-11-19) : `limits()` rend en lecture seule les plafonds posés
        // par l'hôte dans la config — les connecteurs en calculent le plafonnement de leur
        // paramètre de requête (le `limit` de ./loki.sdd). Sans équivalent côté script.
        let mut cfg = base_config(1);
        cfg.limits = QueryLimits {
            max_series: 7,
            max_points: 11,
            max_lines: 50,
            max_bytes: 4096,
        };
        let client = QueryClient::new(cfg).expect("config valide");
        let l = client.limits();
        assert_eq!(
            (l.max_series, l.max_points, l.max_lines, l.max_bytes),
            (7, 11, 50, 4096),
            "la vue reflète la config hôte"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unexpected_response_shape_is_bad_response_never_a_panic() {
        // Handles : « status: "error" sans errorType connu, JSON non conforme → BadResponse ».
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let junk = MockServer::start();
        junk.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).body("<html>proxy error</html>");
        });
        let err = QueryClient::new(base_config(junk.port()))
            .expect("config valide")
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("JSON non conforme typé");
        assert!(
            matches!(err, QueryError::BadResponse(_)),
            "BadResponse attendu pour du non-JSON, rendu : {err:?}"
        );
        let unknown = MockServer::start();
        unknown.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).json_body(serde_json::json!({
                "status": "error", "errorType": "exploded", "error": "the engine is on fire"
            }));
        });
        let err = QueryClient::new(base_config(unknown.port()))
            .expect("config valide")
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("errorType inconnu typé");
        assert!(
            matches!(err, QueryError::BadResponse(_)),
            "BadResponse attendu pour un errorType inconnu, rendu : {err:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn max_series_from_config_truncates_at_the_kernel_gate() {
        // Must « Tenir les plafonds » (amendement 2026-11-19) : le plafond de séries est appliqué
        // par le NOYAU à sa propre porte de flux, plus un `element_limit` apporté par l'appelant.
        // Sous le plafond d'octets : max_series éléments COMPLÈTS rendus sur les 50 servis,
        // truncated: true, pas un de plus.
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).json_body(envelope(&ok_elements(50)));
        });
        let mut cfg = base_config(server.port());
        cfg.limits.max_series = 10;
        let client = QueryClient::new(cfg).expect("config valide");
        let out = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect("le plafond d'éléments est une troncature, pas une erreur");
        assert_eq!(
            out.items.len(),
            10,
            "max_series éléments COMPLÈTS, pas un de plus"
        );
        assert!(out.truncated);
    }

    #[test]
    fn new_rejects_invalid_url_and_unreadable_ca() {
        // Raises de QueryClient::new : URL invalide, CA illisible.
        let cfg = QueryClientConfig {
            base_url: "pas une url".to_string(),
            ..QueryClientConfig::default()
        };
        assert!(
            QueryClient::new(cfg).is_err(),
            "URL invalide refusée à la construction"
        );
        let cfg = QueryClientConfig {
            server_ca: Some("not-a-pem".to_string()),
            ..base_config(1)
        };
        assert!(
            QueryClient::new(cfg).is_err(),
            "CA illisible refusé à la construction"
        );
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « run_blocking ne propage jamais une panique du job »
    // ══════════════════════════════════════════════════════════════════════

    #[cfg(any(feature = "prometheus", feature = "loki"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn run_blocking_rend_le_resultat_du_job() {
        let out = run_blocking(|| Ok(42_u32))
            .await
            .expect("un job qui réussit rend sa valeur");
        assert_eq!(out, 42);
    }

    #[cfg(any(feature = "prometheus", feature = "loki"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn run_blocking_panique_du_job_devient_error_other() {
        let err = run_blocking::<u32>(|| panic!("job en panique"))
            .await
            .expect_err("une panique du job n'est pas propagée");
        assert!(
            matches!(err, QueryError::Other(_)),
            "QueryError::Other attendu pour une panique du job, rendu : {err:?}"
        );
        // Le runtime reste utilisable pour un appel suivant.
        let next = run_blocking(|| Ok(7_u32))
            .await
            .expect("le runtime reste utilisable après une panique du job");
        assert_eq!(next, 7);
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « run_blocking sous current_thread » (limite documentée)
    // ══════════════════════════════════════════════════════════════════════

    #[cfg(any(feature = "prometheus", feature = "loki"))]
    #[tokio::test]
    async fn run_blocking_sous_current_thread_rend_l_erreur_explicite() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).json_body(envelope(&ok_elements(1)));
        });
        let client = QueryClient::new(base_config(server.port())).expect("config valide");
        let res = run_blocking(move || client.stream_query("api/v1/query", complete_matrix_element)).await;
        let err = res.expect_err("sous current_thread, le noyau sync rend son erreur explicite");
        assert!(
            err.to_string().contains("multi-thread"),
            "l'erreur explicite du pont est remontée telle quelle, sans panique : {err}"
        );
    }

    #[test]
    fn basic_debug_redacts_the_password() {
        let cfg = QueryClientConfig {
            auth: QueryAuth::Basic {
                username: "user".into(),
                password: SECRET.into(),
            },
            ..base_config(1)
        };
        assert!(!format!("{cfg:?}").contains(SECRET));
        let mtls = QueryClientConfig {
            auth: QueryAuth::Mtls {
                cert_pem: SECRET.into(),
                key_pem: SECRET.into(),
            },
            ..base_config(1)
        };
        assert!(!format!("{mtls:?}").contains(SECRET));
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « appel hors de tout runtime »
    // ══════════════════════════════════════════════════════════════════════

    #[test]
    fn scenario_appel_hors_de_tout_runtime() {
        // Given aucun runtime tokio : `#[test]` nu (pas `#[tokio::test]`). `stream_query` doit
        // tenir un runtime pour lui-même pendant tout l'appel — la lecture du corps (un
        // `block_on` par morceau) ne panique jamais « there is no reactor running ». La face
        // script (module réel `prometheus_module`) est jouée à part dans ./prometheus.rs.
        crate::set_client_name(|| "vynil-core-tests".to_string());
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(200).json_body(envelope(&ok_elements(2)));
        });
        let client = QueryClient::new(base_config(server.port())).expect("config valide");
        // When `stream_query` reçoit une réponse 200, hors de tout runtime.
        let out = client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect("un 200 est rendu hors runtime, sans panique");
        // Then les résultats sont rendus.
        assert_eq!(out.items.len(), 2, "les deux éléments du 200 sont rendus");
        // When `stream_query` reçoit une 400, hors de tout runtime — le corps d'erreur est lu en
        // flux (même `ChunkReader`), il doit tenir le runtime lui non plus.
        let bad = MockServer::start();
        bad.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.status(400).json_body(serde_json::json!({
                "status": "error",
                "errorType": "bad_data",
                "error": "syntaxe invalide"
            }));
        });
        let bad_client = QueryClient::new(base_config(bad.port())).expect("config valide");
        let err = bad_client
            .stream_query("api/v1/query", complete_matrix_element)
            .expect_err("une 400 est typée hors runtime");
        // Then l'erreur `Syntax` est rendue (message du serveur conservé), sans panique.
        match err {
            QueryError::Syntax(msg) => {
                assert_eq!(msg, "syntaxe invalide", "message du serveur conservé");
            }
            other => panic!("Syntax attendu, rendu : {other:?}"),
        }
    }

    // ══════════════════════════════════════════════════════════════════════
    // Scenario « la requête ne figure pas dans les erreurs »
    // ══════════════════════════════════════════════════════════════════════

    #[tokio::test(flavor = "multi_thread")]
    async fn scenario_la_requete_ne_figure_pas_dans_les_erreurs() {
        crate::set_client_name(|| "vynil-core-tests".to_string());
        // Given une source injoignable et un chemin portant la requête en query.
        let client = no_network_client();
        let err = client
            .stream_query(&format!("api/v1/query?query={SECRET}"), complete_matrix_element)
            .expect_err("source injoignable");
        let shown = err.to_string();
        assert!(
            !shown.contains(SECRET),
            "la requête ne figure dans aucun message d'erreur : {shown}"
        );
        match err {
            QueryError::Unreachable { path, .. } => {
                assert_eq!(
                    path, "/api/v1/query",
                    "le path exclut query et fragment et commence par /"
                );
            }
            other => panic!("Unreachable attendu, rendu : {other:?}"),
        }
        // Given un serveur muet et le même chemin.
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/api/v1/query");
            then.delay(Duration::from_secs(5))
                .status(200)
                .json_body(envelope(&ok_elements(1)));
        });
        let mut cfg = base_config(server.port());
        cfg.timeout = Duration::from_millis(400);
        let silent = QueryClient::new(cfg).expect("config valide");
        let err = silent
            .stream_query(&format!("api/v1/query?query={SECRET}"), complete_matrix_element)
            .expect_err("serveur muet : l'échéance préempte l'envoi");
        let shown = err.to_string();
        assert!(
            !shown.contains(SECRET),
            "la requête ne figure dans aucun message d'erreur : {shown}"
        );
        match err {
            QueryError::Timeout { path, .. } => {
                assert_eq!(
                    path, "/api/v1/query",
                    "le path exclut query et fragment et commence par /"
                );
            }
            other => panic!("Timeout attendu, rendu : {other:?}"),
        }
    }
}
