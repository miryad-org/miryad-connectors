//! Aides privées communes aux faces Rhai des clients (`src/script.sdd`).
//!
//! Ce que les faces Rhai des clients partagent et que `vynil-core` garde privé : métadonnées
//! d'inscription ([`documented`]), type de résultat de script ([`RhaiRes`]) et conversion d'une
//! erreur typée en `EvalAltResult` Rhai avec sa chaîne `source()` ([`rhai_err`], [`rhai_err_str`],
//! via `vynil_core::error_chain`). Jamais ré-exportées de la crate : les faces des clients les
//! utilisent, un script ne les voit jamais.

use rhai::{EvalAltResult, FuncRegistration};

/// Result type used by the Rhai-exposed functions of the clients.
pub(crate) type RhaiRes<T> = std::result::Result<T, Box<EvalAltResult>>;

/// Pose, sous la feature `metadata` seule, le commentaire `///` et les noms des paramètres d'un
/// enregistrement : `rhai::FuncRegistration::with_comments` et
/// `rhai::FuncRegistration::with_params_info` n'existent que sous cette feature de `rhai`.
/// Sans la feature, rien n'est posé — l'enregistrement est identique, la documentation n'est
/// qu'une métadonnée.
#[must_use]
pub(crate) fn documented(reg: FuncRegistration, comments: &[&str], params: &[&str]) -> FuncRegistration {
    #[cfg(feature = "metadata")]
    {
        reg.with_comments(comments.iter().copied())
            .with_params_info(params.iter().copied())
    }
    #[cfg(not(feature = "metadata"))]
    {
        let _ = (comments, params);
        reg
    }
}

/// Convertit une erreur typée en `EvalAltResult` Rhai, avec sa chaîne `source()` complète
/// (`vynil_core::error_chain`, `src/script.sdd`) pour que la cause réelle d'un échec ne soit
/// pas avalée. Générique sur `std::error::Error + 'static` : l'erreur typée de chaque client
/// passe par elle.
#[must_use = "returned conversion must be propagated"]
// Le `Box` est imposé par le contrat d'enregistrement Rhai : une fonction faillible rend
// `Result<_, Box<EvalAltResult>>` (`RhaiRes`, src/script.sdd) ; le passage par valeur est imposé
// par le callback `map_err` des appels.
#[allow(clippy::unnecessary_box_returns, clippy::needless_pass_by_value)]
pub(crate) fn rhai_err<E: std::error::Error + 'static>(e: E) -> Box<EvalAltResult> {
    vynil_core::error_chain(&e).into()
}

/// Convertit une chaîne en `EvalAltResult` Rhai.
#[must_use = "returned conversion must be propagated"]
// Le `Box` est imposé par le contrat d'enregistrement Rhai : une fonction faillible rend
// `Result<_, Box<EvalAltResult>>` (`RhaiRes`, src/script.sdd).
#[allow(clippy::unnecessary_box_returns)]
pub(crate) fn rhai_err_str(e: String) -> Box<EvalAltResult> {
    e.into()
}

#[cfg(test)]
mod tests {
    use super::{rhai_err, rhai_err_str};

    /// Une erreur typée à chaîne `source()` de deux niveaux — remplace l'erreur typée de
    /// n'importe quel client : `rhai_err` est générique sur `std::error::Error + 'static`.
    #[derive(Debug, thiserror::Error)]
    #[error("top level")]
    struct Top {
        #[source]
        cause: Mid,
    }

    #[derive(Debug, thiserror::Error)]
    #[error("middle level")]
    struct Mid;

    // L'erreur typée arrive en script avec sa chaîne `source()` complète (`src/script.sdd`).
    #[test]
    fn rhai_err_porte_la_chaine_source_complete() {
        let err = rhai_err(Top { cause: Mid });
        let message = err.to_string();
        assert!(message.contains("top level"), "top level absent : {message}");
        assert!(
            message.contains("middle level"),
            "la chaîne source() complète attendue : {message}"
        );
    }

    // Le message arrive en script tel quel (préfixe « Runtime error: » propre à rhai, hors
    // contrat de la crate : les tests de feeds n'assertent que la présence du message).
    #[test]
    fn rhai_err_str_porte_le_message_tel_quel() {
        let err = rhai_err_str("bad input".to_string());
        let message = err.to_string();
        assert!(
            message.contains("bad input"),
            "le message attendu dans : {message}"
        );
    }
}
