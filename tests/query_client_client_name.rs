//! Crate d'intégration rattachée à `src/observability/query_client.sdd` (`Owns`) : exerce le Scenario
//! « identité non configurée ». `vynil-core` panique si une requête part avant
//! `set_client_name` ; toute requête réelle vérifie d'abord
//! `vynil_core::client_name_is_set()` et rend sinon `QueryError::Other` nommant
//! `set_client_name`, sans panique et sans requête reçue. Après
//! `miryad_connectors::set_client_name`, `stream_query` rend les résultats.
//!
//! L'identité est un état du PROCESSUS : ce binaire séparé démarre avec aucun nom posé, et
//! un seul `#[test]` enchaîne l'avant puis l'après — l'ordre est le contrat. Aucun accès
//! réseau externe (httpmock, `127.0.0.1`, port éphémère).
//!
//! Lancement : `cargo test --no-default-features --features query_client --test query_client_client_name`.

// Famille panic/unwrap/indexation tolérée dans cette crate de test : en-tête d'exemption
// équivalent à celui de `src/lib.rs`, posé d'après le `Must` de `tooling.sdd` — une crate
// d'intégration n'hérite pas des attributs de la librairie. Groupes `pedantic` et `cargo`
// restent `deny` sous `cfg(test)`.
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::dbg_macro,
        clippy::todo,
        clippy::unimplemented,
        clippy::print_stdout,
        clippy::print_stderr,
        clippy::arithmetic_side_effects,
        clippy::indexing_slicing,
        clippy::unwrap_in_result,
        clippy::panic_in_result_fn
    )
)]
#![cfg(feature = "query_client")]

use httpmock::MockServer;
use httpmock::prelude::GET;
use miryad_connectors::query_client::QueryClient;
use miryad_connectors::query_client::QueryClientConfig;
use miryad_connectors::query_client::QueryError;

// Scenario « identité non configurée » (`src/observability/query_client.sdd`) : un seul test — l'identité
// est un état de processus, l'avant (nom jamais posé) puis l'après (`set_client_name` posé)
// doivent s'enchaîner dans ce même processus, dans cet ordre.
#[test]
fn scenario_identite_non_configuree() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(GET).path("/api/v1/query");
        then.status(200).json_body(serde_json::json!({
            "status": "success",
            "data": { "resultType": "vector", "result": [
                { "metric": { "__name__": "up" }, "value": [1_700_000_000_u64, "1.0"] }
            ] }
        }));
    });
    let cfg = QueryClientConfig {
        base_url: format!("http://127.0.0.1:{}", server.port()),
        ..QueryClientConfig::default()
    };
    let client = QueryClient::new(cfg).expect("config valide");

    // ── Avant : `set_client_name` n'a jamais été appelé dans ce processus. La requête vise
    // le serveur local et échoue en `Other` nommant `set_client_name` — jamais une panique
    // de `vynil-core`, jamais de requête reçue.
    let err = client
        .stream_query("api/v1/query", passthrough)
        .expect_err("identité non posée : stream_query échoue");
    assert!(
        matches!(&err, QueryError::Other(m) if m.contains("set_client_name")),
        "QueryError::Other nommant set_client_name attendu, obtenu : {err:?}"
    );
    assert_eq!(
        mock.calls(),
        0,
        "aucune requête ne doit être reçue sans identité posée"
    );

    // ── Après : le ré-export `miryad_connectors::set_client_name` posé, `stream_query` rend
    // les résultats. Cet appel n'a pas besoin qu'un runtime soit posé sur le fil : hors de tout
    // runtime tokio, le noyau en tient un pour toute la durée de l'appel (`src/observability/query_client.sdd`,
    // `Must` « Sans runtime tokio courant », Scenario « appel hors de tout runtime ») — c'est
    // précisément ce que ce binaire nu (aucun `#[tokio::test]`) vérifie ici.
    miryad_connectors::set_client_name(|| "miryad-connectors-tests".to_string());
    let out = client
        .stream_query("api/v1/query", passthrough)
        .expect("identité posée : stream_query rend les résultats");
    assert_eq!(
        out.items.len(),
        1,
        "l'unique résultat servi est rendu après pose du nom"
    );
    assert_eq!(
        mock.calls(),
        1,
        "la requête autorisée après pose du nom est reçue"
    );
}

/// Hook de forme du test : rend l'élément tel quel (le mappage de forme est celui des
/// connecteurs `prometheus` / `loki`, pas ce que ce binaire exerce).
// Justifié (`tooling.sdd` « #[allow] … avec une ligne de justification citant la spec ») : le
// `Result` est imposé par le contrat de `stream_query` (`src/observability/query_client.sdd`, `Exposes` — le
// hook de forme est faillible : `QueryError::NonFinite` ou toute erreur connecteur). Ce hook ne
// peut échouer que sur une forme qu'il ne sert jamais : le `Result` reste, la panne non.
#[allow(clippy::unnecessary_wraps)]
fn passthrough(v: &serde_json::Value) -> Result<serde_json::Value, QueryError> {
    Ok(v.clone())
}
