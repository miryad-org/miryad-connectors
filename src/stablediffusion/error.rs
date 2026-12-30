//! Taxonomie d'erreur du client d'images : configuration, transport, statut HTTP rejeté,
//! réponse invalide, requête invalide, sous codes `MRD-SDIFFUSION-NNN`. Compile seulement sous
//! la feature `stablediffusion`.

use thiserror::Error;

/// Erreur du client `stablediffusion`. Seul `client.rs` construira ces variantes.
///
/// `reqwest::Error` embarqué interdit `Clone` et `PartialEq` : le type ne dérive que `Debug`
/// et `Error`. Pas de `From<reqwest::Error>` : le client choisit explicitement la variante.
#[derive(Debug, Error)]
pub enum StableDiffusionError {
    /// `MRD-SDIFFUSION-001` — `Config` : `base_url`, clé ou timeout refusés à la construction
    /// du client.
    #[error("MRD-SDIFFUSION-001: invalid configuration: {0}")]
    Config(String),
    /// `MRD-SDIFFUSION-002` — `Transport` : échec réseau ou délai dépassé pendant l'appel.
    #[error("MRD-SDIFFUSION-002: transport error: {0}")]
    Transport(reqwest::Error),
    /// `MRD-SDIFFUSION-003` — `Status` : réponse hors `2xx`. `body` est tronqué à 512 caractères
    /// par le client à la construction, jamais par cette erreur.
    #[error("MRD-SDIFFUSION-003: image server rejected request (status {status}): {body}")]
    Status {
        /// Code numérique observé sur la réponse.
        status: u16,
        /// Début du corps de réponse, tronqué à 512 caractères.
        body: String,
    },
    /// `MRD-SDIFFUSION-004` — `InvalidResponse` : réponse `2xx` non désérialisable en
    /// `ImageResponse`, ou corps illisible.
    #[error("MRD-SDIFFUSION-004: invalid response: {0}")]
    InvalidResponse(String),
    /// `MRD-SDIFFUSION-005` — `InvalidRequest` : requête refusée avant envoi (paramètres
    /// d'image impossibles à sérialiser, par exemple).
    #[error("MRD-SDIFFUSION-005: invalid request: {0}")]
    InvalidRequest(String),
}

impl StableDiffusionError {
    /// Indique si rejouer la requête peut aboutir. `Config`, `InvalidResponse` et
    /// `InvalidRequest` sont déterministes ; `Transport` n'est retryable que sur délai ou
    /// connexion ; `Status` l'est pour `429` et tout `5xx`.
    #[must_use]
    pub fn retryable(&self) -> bool {
        match self {
            Self::Config(_) | Self::InvalidResponse(_) | Self::InvalidRequest(_) => false,
            Self::Transport(err) => err.is_timeout() || err.is_connect(),
            Self::Status { status, .. } => *status == 429 || *status >= 500,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StableDiffusionError;

    /// Scenario « les codes sont stables et la retryabilité suit le statut » (`error.sdd`) :
    /// une variante de chaque sorte et les statuts `400`, `403`, `429`, `500` ; les codes
    /// vont de `-001` à `-005` et seuls `429` et `500` sont retryables.
    #[test]
    fn codes_stables_et_retryabilite_suivent_le_statut() {
        let Err(builder_err) = reqwest::Client::new().get("http://[::1").build() else {
            panic!("une URL invalide devait échouer à la construction de la requête");
        };
        let cases: [(StableDiffusionError, &str, bool); 8] = [
            (
                StableDiffusionError::Config("x".to_string()),
                "MRD-SDIFFUSION-001: invalid configuration: x",
                false,
            ),
            (
                StableDiffusionError::Transport(builder_err),
                "MRD-SDIFFUSION-002: transport error: ",
                false,
            ),
            (
                StableDiffusionError::Status {
                    status: 400,
                    body: "boom".to_string(),
                },
                "MRD-SDIFFUSION-003: image server rejected request (status 400): boom",
                false,
            ),
            (
                StableDiffusionError::Status {
                    status: 403,
                    body: "boom".to_string(),
                },
                "MRD-SDIFFUSION-003: image server rejected request (status 403): boom",
                false,
            ),
            (
                StableDiffusionError::Status {
                    status: 429,
                    body: "boom".to_string(),
                },
                "MRD-SDIFFUSION-003: image server rejected request (status 429): boom",
                true,
            ),
            (
                StableDiffusionError::Status {
                    status: 500,
                    body: "boom".to_string(),
                },
                "MRD-SDIFFUSION-003: image server rejected request (status 500): boom",
                true,
            ),
            (
                StableDiffusionError::InvalidResponse("y".to_string()),
                "MRD-SDIFFUSION-004: invalid response: y",
                false,
            ),
            (
                StableDiffusionError::InvalidRequest("z".to_string()),
                "MRD-SDIFFUSION-005: invalid request: z",
                false,
            ),
        ];
        for (err, expected, retryable) in cases {
            let rendered = err.to_string();
            assert!(
                rendered.starts_with(expected),
                "rendu inattendu, préfixe attendu `{expected}` : {rendered}"
            );
            assert_eq!(
                err.retryable(),
                retryable,
                "retryabilité inattendue pour `{expected}`"
            );
        }
    }
}
