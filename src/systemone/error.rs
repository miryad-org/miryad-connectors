//! Taxonomie d'erreur du client System One : configuration, transport, statut HTTP rejeté,
//! réponse invalide, sous codes `MRD-SYSTEMONE-NNN`. Compile seulement sous la feature `systemone`.

use std::fmt;

use thiserror::Error;

/// Erreur du client `systemone`. Seul `client.rs` construit ces variantes.
///
/// `reqwest::Error` embarqué interdit `Clone` et `PartialEq` : le type ne dérive que `Error`.
/// `Debug` est écrit à la main (`error.sdd`, audits 7a et 7c) : le corps d'une réponse distante
/// y est rendu `<redacted>`. Pas de `From<reqwest::Error>` : le client choisit explicitement la
/// variante.
#[derive(Error)]
pub enum SystemOneError {
    /// `MRD-SYSTEMONE-001` — `Config` : `base_url`, `timeout_secs` ou schéma refusés à la
    /// construction du client.
    #[error("MRD-SYSTEMONE-001: invalid configuration: {0}")]
    Config(String),
    /// `MRD-SYSTEMONE-002` — `Transport` : échec réseau ou délai dépassé pendant `ask`.
    #[error("MRD-SYSTEMONE-002: transport error: {0}")]
    Transport(reqwest::Error),
    /// `MRD-SYSTEMONE-003` — `Status` : réponse hors `2xx`. Le corps distant n'apparaît jamais
    /// dans le message ; `body` est tronqué à 512 caractères par le client à la construction,
    /// jamais par cette erreur.
    #[error("MRD-SYSTEMONE-003: system one rejected request (status {status})")]
    Status {
        /// Code numérique observé sur la réponse.
        status: u16,
        /// Début du corps de réponse, tronqué à 512 caractères.
        body: String,
    },
    /// `MRD-SYSTEMONE-004` — `InvalidResponse` : réponse `2xx` non désérialisable en
    /// `SystemOneResponse`, ou corps illisible.
    #[error("MRD-SYSTEMONE-004: invalid response: {0}")]
    InvalidResponse(String),
}

/// `Debug` écrit à la main (`error.sdd`) : `Status` rend son `body` sous la forme
/// `<redacted>` (`status` rendu) ; les autres variantes gardent leur rendu habituel.
impl fmt::Debug for SystemOneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) => f.debug_tuple("Config").field(message).finish(),
            Self::Transport(err) => f.debug_tuple("Transport").field(err).finish(),
            Self::Status { status, .. } => f
                .debug_struct("Status")
                .field("status", status)
                .field("body", &"<redacted>")
                .finish(),
            Self::InvalidResponse(message) => f.debug_tuple("InvalidResponse").field(message).finish(),
        }
    }
}

impl SystemOneError {
    /// Indique si rejouer la requête peut aboutir. `Config` et `InvalidResponse` sont
    /// déterministes ; `Transport` n'est retryable que sur délai ou connexion ; `Status` l'est
    /// pour `429`, `529` et tout `5xx`.
    #[must_use]
    pub fn retryable(&self) -> bool {
        match self {
            Self::Config(_) | Self::InvalidResponse(_) => false,
            Self::Transport(err) => err.is_timeout() || err.is_connect(),
            Self::Status { status, .. } => *status == 429 || *status == 529 || *status >= 500,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SystemOneError;

    /// Scenario « les codes et messages sont stables » : une variante de chaque sorte, chaque
    /// `to_string()` commence par son code `MRD-SYSTEMONE-001` à `-004`.
    #[test]
    fn codes_et_messages_sont_stables() {
        let Err(builder_err) = reqwest::Client::new().get("http://[::1").build() else {
            panic!("une URL invalide devait échouer à la construction de la requête");
        };
        let cases = [
            (
                SystemOneError::Config("x".to_string()),
                "MRD-SYSTEMONE-001: invalid configuration: x",
            ),
            (
                SystemOneError::Transport(builder_err),
                "MRD-SYSTEMONE-002: transport error: ",
            ),
            (
                SystemOneError::Status {
                    status: 422,
                    body: "boom".to_string(),
                },
                "MRD-SYSTEMONE-003: system one rejected request (status 422)",
            ),
            (
                SystemOneError::InvalidResponse("y".to_string()),
                "MRD-SYSTEMONE-004: invalid response: y",
            ),
        ];
        for (err, prefix) in cases {
            let rendered = err.to_string();
            assert!(
                rendered.starts_with(prefix),
                "rendu inattendu, préfixe attendu `{prefix}` : {rendered}"
            );
        }
    }

    /// Scenario « la retryabilité suit le statut » : `429`, `529`, `500`, `503` retryables ;
    /// `401`, `422`, `404` non retryables.
    #[test]
    fn retryabilite_suit_le_statut() {
        let status = |status: u16| SystemOneError::Status {
            status,
            body: String::new(),
        };
        for code in [429, 529, 500, 503] {
            assert!(status(code).retryable(), "{code} doit être retryable");
        }
        for code in [401, 422, 404] {
            assert!(!status(code).retryable(), "{code} ne doit pas être retryable");
        }
    }

    /// Scenario « le corps distant n'apparaît ni dans le message ni dans Debug » (`error.sdd`,
    /// audits 7a et 7c) : `Display` omet le corps, `Debug` écrit à la main le rend
    /// `<redacted>` (`status` rendu), le champ `body` reste lisible par accès direct.
    #[test]
    fn corps_distant_n_apparait_ni_dans_le_message_ni_dans_debug() {
        let err = SystemOneError::Status {
            status: 400,
            body: "secret-du-serveur".to_string(),
        };
        let display = err.to_string();
        assert_eq!(
            display,
            "MRD-SYSTEMONE-003: system one rejected request (status 400)"
        );
        assert!(
            !display.contains("secret-du-serveur"),
            "fuite du corps dans Display : {display}"
        );
        let debug = format!("{err:?}");
        assert!(
            !debug.contains("secret-du-serveur"),
            "fuite du corps dans Debug : {debug}"
        );
        assert!(debug.contains("<redacted>"), "marqueur absent : {debug}");
        assert!(debug.contains("400"), "statut absent du Debug : {debug}");
        match &err {
            SystemOneError::Status { body, .. } => {
                assert_eq!(body, "secret-du-serveur", "corps illisible par accès direct");
            }
            other => panic!("Status attendu, reçu {other:?}"),
        }
    }

    /// Scenario « config et réponse invalides ne se rejouent pas » : `Config` et
    /// `InvalidResponse` ne sont jamais retryables.
    #[test]
    fn config_et_reponse_invalides_ne_se_rejouent_pas() {
        assert!(!SystemOneError::Config("x".to_string()).retryable());
        assert!(!SystemOneError::InvalidResponse("y".to_string()).retryable());
    }
}
