//! Crate d'intégration rattachée à `src/feeds/mod.sdd` (`Owns`) : exerce le Scenario
//! « identité non configurée ». `vynil-core` panique si une requête part avant
//! `set_client_name` ; toute requête réelle vérifie d'abord
//! `vynil_core::client_name_is_set()` et rend sinon `FeedError::Other` nommant
//! `set_client_name`, sans panique et sans requête reçue. Après
//! `miryad_connectors::set_client_name`, `feed_read` rend les entrées.
//!
//! L'identité est un état du PROCESSUS : ce binaire séparé démarre avec aucun nom posé, et
//! un seul `#[test]` enchaîne l'avant puis l'après — l'ordre est le contrat. Aucun accès
//! réseau externe (httpmock, `127.0.0.1`, port éphémère).
//!
//! Lancement : `cargo test --no-default-features --features feeds --test feeds_client_name`.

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
#![cfg(feature = "feeds")]

use httpmock::MockServer;
use httpmock::prelude::GET;
use miryad_connectors::feeds::FeedClient;
use miryad_connectors::feeds::FeedCursor;
use miryad_connectors::feeds::FeedError;
use miryad_connectors::feeds::feed_poll;
use miryad_connectors::feeds::feed_read;

// Deux entrées guidées, même forme que les fixtures de `src/feeds/mod.rs`.
const ATOM_TWO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Flux de test</title>
  <id>urn:uuid:feed-identite</id>
  <updated>2026-01-01T00:00:00Z</updated>
  <entry>
    <title>Premiere entree</title>
    <link href="http://example.org/1"/>
    <id>g1</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </entry>
  <entry>
    <title>Deuxieme entree</title>
    <link href="http://example.org/2"/>
    <id>g2</id>
    <updated>2026-01-01T00:00:00Z</updated>
  </entry>
</feed>
"#;

// Scenario « identité non configurée » (`src/feeds/mod.sdd`) : un seul test — l'identité est un
// état de processus, l'avant (nom jamais posé) puis l'après (`set_client_name` posé) doivent
// s'enchaîner dans ce même processus, dans cet ordre.
#[test]
fn scenario_identite_non_configuree() {
    let server = MockServer::start();
    let feed = server.mock(|when, then| {
        when.method(GET).path("/f.xml");
        then.status(200).body(ATOM_TWO);
    });
    let url = format!("{}/f.xml", server.base_url());

    // ── Avant : `set_client_name` n'a jamais été appelé dans ce processus. Les trois voies
    // visent le serveur local et échouent en `Other` nommant `set_client_name` — jamais une
    // panique de `vynil-core`, jamais de requête reçue.
    let err = feed_read(&url, None).expect_err("identité non posée : feed_read échoue");
    assert!(
        matches!(&err, FeedError::Other(m) if m.contains("set_client_name")),
        "FeedError::Other nommant set_client_name attendu, obtenu : {err:?}"
    );

    let err = feed_poll(&url, &FeedCursor::default()).expect_err("identité non posée : feed_poll échoue");
    assert!(
        matches!(&err, FeedError::Other(m) if m.contains("set_client_name")),
        "FeedError::Other nommant set_client_name attendu, obtenu : {err:?}"
    );

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime multi-thread");
    let err = runtime
        .block_on(FeedClient::new().read(&url, None))
        .expect_err("identité non posée : FeedClient::read échoue");
    assert!(
        matches!(&err, FeedError::Other(m) if m.contains("set_client_name")),
        "FeedError::Other nommant set_client_name attendu, obtenu : {err:?}"
    );

    assert_eq!(
        feed.calls(),
        0,
        "aucune requête ne doit être reçue sans identité posée"
    );

    // ── Après : le ré-export `miryad_connectors::set_client_name` posé, `feed_read` rend les
    // entrées. Le serveur de test écoute sur 127.0.0.1 : la politique par défaut (adresses
    // publiques seules) le refuserait — la politique posée par l'hôte autorise le loopback,
    // comme un hôte le ferait pour un serveur de flux local.
    miryad_connectors::feeds::set_feeds_net_policy(miryad_connectors::feeds::FeedsNetPolicy {
        allowed_cidrs: vec!["127.0.0.1/32".parse().expect("préfixe CIDR valide")],
        ..Default::default()
    });
    miryad_connectors::set_client_name(|| "miryad-connectors-tests".to_string());
    let entries = feed_read(&url, None).expect("identité posée : feed_read rend les entrées");
    assert_eq!(
        entries.iter().map(|e| e.guid.as_str()).collect::<Vec<_>>(),
        vec!["g1", "g2"],
        "les deux entrées du flux, dans l'ordre"
    );
    assert_eq!(
        feed.calls(),
        1,
        "la requête autorisée après pose du nom est reçue"
    );
}
