//! Forme affichable d'une URL d'hôte sans secret (`src/redact.sdd`) : une seule fonction pour
//! rendre une `base_url` dans un `Debug` ou une trace, partagée par les clients `systemone` et
//! `stablediffusion`.

/// Rend `url` sans identifiants, sans query ni fragment ; toute chaîne qui ne se lit pas comme
/// une URL `http`/`https` à hôte rend `<unreadable base_url>` (`redact.sdd`).
#[must_use]
pub(crate) fn display_url(url: &str) -> String {
    const UNREADABLE: &str = "<unreadable base_url>";
    let Ok(mut parsed) = reqwest::Url::parse(url) else {
        return UNREADABLE.to_string();
    };
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return UNREADABLE.to_string();
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    parsed.as_str().to_string()
}

#[cfg(test)]
mod tests {
    use super::display_url;

    /// Scenario « les identifiants et la query disparaissent » (`redact.sdd`).
    #[test]
    fn les_identifiants_et_la_query_disparaissent() {
        assert_eq!(
            display_url("https://u:p@hote:8443/api?token=t#f"),
            "https://hote:8443/api"
        );
    }

    /// Scenario « une URL illisible n'est jamais recopiée » (`redact.sdd`).
    #[test]
    fn une_url_illisible_n_est_jamais_recopiee() {
        for entree in ["u:p@hote", "pas une url"] {
            assert_eq!(
                display_url(entree),
                "<unreadable base_url>",
                "entrée `{entree}` recopiée telle quelle"
            );
        }
    }
}
