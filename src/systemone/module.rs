//! Face Rhai de l'hôte du connecteur System One (`module.sdd`) : `systemone_module` lie un
//! [`SystemOneClient`] et un modèle choisi par l'hôte, et expose au script quatre fonctions —
//! `ask(state, questions)` et les constructeurs de questions typées `noul`, `choice`, `score`.
//! Le script pose des questions sur un `state` commun et lit les réponses par identifiant de
//! question ; il ne voit ni l'endpoint, ni la clé, ni le modèle : l'hôte les fixe. Aucune
//! inscription globale : l'hôte enregistre le module sous le nom de son choix
//! (`rhai::Engine::register_static_module`).

use rhai::{Dynamic, FnNamespace, FuncRegistration, Map, Module};

use super::client::SystemOneClient;
use super::client::SystemOneRequest;
use crate::script::{RhaiRes, documented, rhai_err, rhai_err_str};

/// `///` comment and parameter names of `ask` (carried under `metadata` only).
const ASK_DOC: &[&str] = &[
    "/// Ask the model the typed questions of `questions` (a non-empty map, every value a map)",
    "/// about `state` (a string, a map or an array), and returns the map of answers indexed by",
    "/// question id. Fails as a script error on invalid questions, and typably on client errors",
    "/// (MRD-SYSTEMONE-NNN). The endpoint, the key and the model are the host's alone.",
];
const ASK_PARAMS: &[&str] = &["state: string|map|array", "questions: map", "map"];

/// `///` comment and parameter names of the `noul` constructor, one source for both arities.
const NOUL_DOC: &[&str] = &[
    "/// Builds the typed question `#{type: \"noul\", instructions, criteria?}` — no call is made;",
    "/// the content is the API's to decide.",
];
const NOUL_PARAMS: &[&str] = &["instructions: any", "map"];
const NOUL_WITH_CRITERIA_PARAMS: &[&str] = &["instructions: any", "criteria: any", "map"];

/// `///` comment and parameter names of the `choice` constructor.
const CHOICE_DOC: &[&str] = &[
    "/// Builds the typed question `#{type: \"choice\", criteria, instructions}` — no call is",
    "/// made; `criteria` is a map, the content is the API's to decide. `instructions` is",
    "/// mandatory.",
];
const CHOICE_PARAMS: &[&str] = &["criteria: map", "instructions: any", "map"];

/// `///` comment and parameter names of the `score` constructor.
const SCORE_DOC: &[&str] = &[
    "/// Builds the typed question `#{type: \"score\", criteria, instructions}` — no call is",
    "/// made; `criteria` is an array, the content is the API's to decide. `instructions` is",
    "/// mandatory.",
];
const SCORE_PARAMS: &[&str] = &["criteria: array", "instructions: any", "map"];

/// Host module of the connector: the script functions `ask`, `noul`, `choice` and `score` bound
/// to `client` and the host-chosen `model`, registrable by
/// [`rhai::Engine::register_static_module`] under the host's chosen name (`module.sdd`). There
/// is no global registrar by design: a client is bound to one configured instance, with no
/// handle type script-side.
#[cfg_attr(docsrs, doc(cfg(all(feature = "systemone", feature = "rhai"))))]
#[must_use]
pub fn systemone_module(client: SystemOneClient, model: impl Into<String>) -> Module {
    let mut module = Module::new();
    let model = model.into();
    let ask_client = client;
    let _ = documented(
        FuncRegistration::new("ask").with_namespace(FnNamespace::Internal),
        ASK_DOC,
        ASK_PARAMS,
    )
    .set_into_module(&mut module, move |state: Dynamic, questions: Map| {
        ask_impl(&ask_client, &model, &state, &questions)
    });
    set_question_fns(&mut module);
    module
}

/// Poses the three question constructors `noul`, `choice` and `score` on `module` — pure map
/// building, no call ever goes out (`module.sdd`).
fn set_question_fns(module: &mut Module) {
    let _ = documented(
        FuncRegistration::new("noul").with_namespace(FnNamespace::Internal),
        NOUL_DOC,
        NOUL_PARAMS,
    )
    .set_into_module(module, |instructions: Dynamic| noul_question(instructions, None));
    let _ = documented(
        FuncRegistration::new("noul").with_namespace(FnNamespace::Internal),
        NOUL_DOC,
        NOUL_WITH_CRITERIA_PARAMS,
    )
    .set_into_module(module, |instructions: Dynamic, criteria: Dynamic| {
        noul_question(instructions, Some(criteria))
    });
    let _ = documented(
        FuncRegistration::new("choice").with_namespace(FnNamespace::Internal),
        CHOICE_DOC,
        CHOICE_PARAMS,
    )
    .set_into_module(module, |criteria: Dynamic, instructions: Dynamic| {
        choice_question(criteria, instructions)
    });
    let _ = documented(
        FuncRegistration::new("score").with_namespace(FnNamespace::Internal),
        SCORE_DOC,
        SCORE_PARAMS,
    )
    .set_into_module(module, |criteria: Dynamic, instructions: Dynamic| {
        score_question(criteria, instructions)
    });
}

/// `ask(state, questions)` : validation des questions avant tout appel, envoi du corps
/// `{model, state, questions}` tel quel par [`vynil_core::rt::block_on`], rendu de la map des
/// réponses indexée par identifiant de question (`module.sdd`). Toute erreur — questions
/// invalides, client, pont — est une erreur de script avec sa chaîne `source()`, jamais une
/// panique.
fn ask_impl(client: &SystemOneClient, model: &str, state: &Dynamic, questions: &Map) -> RhaiRes<Map> {
    let questions = questions_to_json(questions)?;
    let request = SystemOneRequest {
        model: model.to_string(),
        state: to_json(state)?,
        questions,
    };
    // Le script ne peut pas `await` : le pont conduit le client to completion sur le fil appelant
    // — runtime temporaire hors de tout runtime tokio courant (`vynil_core::rt`, `module.sdd`).
    let response = vynil_core::rt::block_on(client.ask(&request))
        .map_err(rhai_err)?
        .map_err(rhai_err)?;
    answers_to_map(response.answers)
}

/// Validation et conversion JSON de `questions` : une map non vide dont chaque valeur est une
/// map, refusées avant qu'aucune requête ne parte (`module.sdd`). Identifiants en clés, valeurs
/// transmises telles quelles : le contenu est à l'API de le décider (`Must not`).
fn questions_to_json(questions: &Map) -> RhaiRes<serde_json::Map<String, serde_json::Value>> {
    if questions.is_empty() {
        return Err(rhai_err_str(
            "systemone::ask : questions vides — au moins une question attendue".to_string(),
        ));
    }
    let mut json_questions = serde_json::Map::new();
    for (id, value) in questions {
        if !value.is::<Map>() {
            return Err(rhai_err_str(format!(
                "systemone::ask : la question \"{id}\" doit être une map"
            )));
        }
        json_questions.insert(id.to_string(), to_json(value)?);
    }
    Ok(json_questions)
}

/// Une valeur de script en JSON, telle quelle : chaîne, map, tableau, nombre, booléen — le
/// module ne valide ni ne réinterprète (`module.sdd`, `Must not`).
fn to_json(value: &Dynamic) -> RhaiRes<serde_json::Value> {
    serde_json::to_value(value).map_err(rhai_err)
}

/// La map des réponses en map de script, indexée par identifiant de question. Le `to_dynamic`
/// d'une map JSON rend toujours une map Rhai ; la garde tient la promesse de non-panique
/// (`module.sdd`).
fn answers_to_map(answers: serde_json::Map<String, serde_json::Value>) -> RhaiRes<Map> {
    let dynamic = rhai::serde::to_dynamic(answers)?;
    dynamic
        .try_cast::<Map>()
        .ok_or_else(|| rhai_err_str("systemone::ask : les réponses ne forment pas une map".to_string()))
}

/// `#{type: "noul", instructions, criteria?}` — `criteria` absent dans la forme à un argument.
#[must_use]
fn noul_question(instructions: Dynamic, criteria: Option<Dynamic>) -> Map {
    let mut map = Map::new();
    map.insert("type".into(), Dynamic::from("noul"));
    map.insert("instructions".into(), instructions);
    if let Some(criteria) = criteria {
        map.insert("criteria".into(), criteria);
    }
    map
}

/// `#{type: "choice", criteria, instructions}` — `instructions` est obligatoire (`module.sdd`).
#[must_use]
fn choice_question(criteria: Dynamic, instructions: Dynamic) -> Map {
    let mut map = Map::new();
    map.insert("type".into(), Dynamic::from("choice"));
    map.insert("criteria".into(), criteria);
    map.insert("instructions".into(), instructions);
    map
}

/// `#{type: "score", criteria, instructions}` — même forme que [`choice_question`], type
/// `score`.
#[must_use]
fn score_question(criteria: Dynamic, instructions: Dynamic) -> Map {
    let mut map = Map::new();
    map.insert("type".into(), Dynamic::from("score"));
    map.insert("criteria".into(), criteria);
    map.insert("instructions".into(), instructions);
    map
}

#[cfg(test)]
mod tests {
    use super::systemone_module;
    use crate::systemone::SystemOneClient;
    use crate::systemone::SystemOneConfig;
    use axum::Router;
    use axum::body::Bytes;
    use axum::http::StatusCode;
    use axum::http::header;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use rhai::{Dynamic, Engine, Module};
    use serde_json::{Value, json};
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    /// Port local garanti fermé (bind puis drop du listener) — même motif que
    /// `tests/systemone_client.rs` : toute requête qui y partirait échoue en transport.
    fn closed_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local");
        listener.local_addr().expect("adresse locale").port()
    }

    fn client_on(base_url: String) -> SystemOneClient {
        SystemOneClient::new(SystemOneConfig::new(base_url)).expect("configuration de test valide")
    }

    fn engine_with(module: Module) -> Engine {
        let mut engine = Engine::new();
        engine.register_static_module("systemone", module.into());
        engine
    }

    /// Journal des corps de requête reçus par un serveur local.
    #[derive(Clone, Default)]
    struct Recorder {
        bodies: Arc<Mutex<Vec<Value>>>,
    }

    impl Recorder {
        fn push(&self, body: Value) {
            self.bodies.lock().expect("verrou du journal").push(body);
        }
        fn all(&self) -> Vec<Value> {
            self.bodies.lock().expect("verrou du journal").clone()
        }
    }

    /// Lance un routeur axum sur `127.0.0.1:0`, enregistre chaque corps de requête dans
    /// `recorder` et répond `response` en JSON. Renvoie son URL de base.
    async fn spawn_recording(recorder: Recorder, response: Value) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local");
        let addr = listener.local_addr().expect("adresse locale");
        tokio::spawn(async move {
            let app = Router::new().route(
                "/v1/systemone",
                post(move |payload: Bytes| {
                    let recorder = recorder.clone();
                    let response = response.clone();
                    async move {
                        recorder.push(serde_json::from_slice(&payload).unwrap_or(Value::Null));
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "application/json")],
                            response.to_string(),
                        )
                            .into_response()
                    }
                }),
            );
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    /// Scenario « un appel porte plusieurs questions sur le même state » (`module.sdd`) : le
    /// serveur reçoit une seule requête, au corps attendu, et le script lit chaque réponse par
    /// identifiant de question.
    #[tokio::test(flavor = "multi_thread")]
    async fn un_appel_porte_plusieurs_questions_sur_le_meme_state() {
        let recorder = Recorder::default();
        let base = spawn_recording(
            recorder.clone(),
            json!({
                "model": "m",
                "answers": {"n": {"noul": true}, "c": {"choice": "x"}, "s": {"score": 0.5}}
            }),
        )
        .await;
        let engine = engine_with(systemone_module(client_on(base), "m"));
        let out = engine
            .eval::<Dynamic>(
                "let state = #{a: 1}; \
                 let r = systemone::ask(state, #{ \
                     n: systemone::noul(\"Oui ?\"), \
                     c: systemone::choice(#{options: [\"x\", \"y\"]}, \"Choisis\"), \
                     s: systemone::score([1, 2], \"Note\") }); \
                 r.n.noul == true && r.c.choice == \"x\" && r.s.score == 0.5",
            )
            .expect("un seul appel porte les trois questions");
        assert!(
            out.cast::<bool>(),
            "les trois réponses sont lues par identifiant de question"
        );
        let received = recorder.all();
        assert_eq!(
            received.len(),
            1,
            "une seule requête attendue, obtenu : {}",
            received.len()
        );
        assert_eq!(
            received.into_iter().next().expect("une requête reçue"),
            json!({
                "model": "m",
                "state": {"a": 1},
                "questions": {
                    "n": {"type": "noul", "instructions": "Oui ?"},
                    "c": {"type": "choice", "criteria": {"options": ["x", "y"]}, "instructions": "Choisis"},
                    "s": {"type": "score", "criteria": [1, 2], "instructions": "Note"}
                }
            })
        );
    }

    /// Scenario « choice et score exigent instructions » (`module.sdd`) : le module pointe un
    /// port fermé ; les inscriptions à un argument de `choice` et `score` n'existent plus —
    /// chaque appel échoue, l'API en décidant du contenu (`instructions` obligatoire).
    #[test]
    fn choice_et_score_exigent_instructions() {
        let engine = engine_with(systemone_module(
            client_on(format!("http://127.0.0.1:{}", closed_port())),
            "m",
        ));
        let choice_error = engine
            .eval::<Dynamic>("systemone::choice(#{a: \"x\"})")
            .expect_err("la forme à un argument de choice n'existe pas");
        assert!(
            choice_error
                .to_string()
                .contains("Function not found: systemone::choice (map)"),
            "rhai doit signaler l'absence de la fonction à un argument, obtenu : {choice_error}"
        );
        let score_error = engine
            .eval::<Dynamic>("systemone::score([\"a\"])")
            .expect_err("la forme à un argument de score n'existe pas");
        assert!(
            score_error
                .to_string()
                .contains("Function not found: systemone::score (array)"),
            "rhai doit signaler l'absence de la fonction à un argument, obtenu : {score_error}"
        );
    }

    /// Scenario « les constructeurs ne font aucun appel » (`module.sdd`) : le module pointe un
    /// port fermé — toute requête échouerait ; les trois constructeurs rendent malgré tout
    /// leurs maps, `criteria` absent pour la forme à un argument de `noul`.
    #[test]
    fn les_constructeurs_ne_font_aucun_appel() {
        let engine = engine_with(systemone_module(
            client_on(format!("http://127.0.0.1:{}", closed_port())),
            "m",
        ));
        let out = engine
            .eval::<Dynamic>(
                "let a = systemone::noul(\"Oui ?\"); \
                 let b = systemone::choice(#{options: [\"x\"]}, \"Choisis\"); \
                 let c = systemone::score([1], \"Note\"); \
                 a.type == \"noul\" && a.instructions == \"Oui ?\" && a.criteria == () \
                     && b.type == \"choice\" && b.criteria.options[0] == \"x\" && b.instructions == \"Choisis\" \
                     && c.type == \"score\" && c.criteria[0] == 1 && c.instructions == \"Note\"",
            )
            .expect("les constructeurs ne font aucun appel, port fermé sans objet");
        assert!(out.cast::<bool>(), "les trois maps sont obtenues sans erreur");
    }

    /// Scenario « questions invalides refusées avant l'appel » (`module.sdd`) : le serveur local
    /// compte les requêtes ; `#{}` (map vide) puis `#{a: 1}` (valeur non-map) échouent sans
    /// qu'aucune requête ne parte.
    #[tokio::test(flavor = "multi_thread")]
    async fn questions_invalides_refusees_avant_l_appel() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local");
        let addr = listener.local_addr().expect("adresse locale");
        tokio::spawn(async move {
            let app = Router::new().route(
                "/v1/systemone",
                post(move || {
                    let counter = counter.clone();
                    async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::OK, "{\"model\":\"m\",\"answers\":{}}").into_response()
                    }
                }),
            );
            let _ = axum::serve(listener, app).await;
        });
        let engine = engine_with(systemone_module(client_on(format!("http://{addr}")), "m"));
        let empty = engine
            .eval::<Dynamic>("systemone::ask(\"s\", #{})")
            .expect_err("la map vide de questions est refusée");
        assert!(
            empty.to_string().contains("questions"),
            "le message nomme questions : {empty}"
        );
        let not_a_map = engine
            .eval::<Dynamic>("systemone::ask(\"s\", #{a: 1})")
            .expect_err("la valeur qui n'est pas une map est refusée");
        assert!(
            not_a_map.to_string().contains("question \"a\""),
            "le message nomme la question fautive : {not_a_map}"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "aucune requête ne doit être partie"
        );
    }

    /// Scenario « une erreur du client arrive sans secret » (`module.sdd`) : une `base_url` à
    /// identifiants pointe un port fermé ; l'erreur porte `MRD-SYSTEMONE-002` et ne contient ni
    /// le mot de passe ni l'hôte.
    #[tokio::test(flavor = "multi_thread")]
    async fn une_erreur_du_client_arrive_sans_secret() {
        let port = closed_port();
        let config = SystemOneConfig {
            base_url: format!("http://u:secretpw@127.0.0.1:{port}"),
            ..SystemOneConfig::new("http://127.0.0.1")
        };
        let client = SystemOneClient::new(config).expect("configuration de test valide");
        let engine = engine_with(systemone_module(client, "m"));
        let err = engine
            .eval::<Dynamic>("systemone::ask(\"s\", #{q: systemone::noul(\"Oui ?\")})")
            .expect_err("un port fermé doit échouer");
        let message = err.to_string();
        assert!(
            message.contains("MRD-SYSTEMONE-002"),
            "code d'erreur attendu, obtenu : {message}"
        );
        assert!(
            !message.contains("secretpw"),
            "fuite de mot de passe dans l'erreur : {message}"
        );
        let host = format!("127.0.0.1:{port}");
        assert!(
            !message.contains(&host),
            "fuite de l'hôte dans l'erreur : {message}"
        );
    }

    /// Scenario « deux appels successifs hors runtime » (`module.sdd`) : un script exécuté hors
    /// de tout runtime tokio — `#[test]` ordinaire, le serveur sur un autre thread (avec son
    /// propre runtime). Chaque `ask` passe par `vynil_core::rt::block_on`, qui tient son runtime
    /// temporaire ; les deux appels réussissent.
    #[test]
    fn deux_appels_successifs_hors_runtime() {
        // Le listener est bind sur le fil du test, avant que le fil serveur ne démarre : le port
        // existe même si axum n'a pas encore commencé à accepter. Un socket std est bloquant par
        // défaut ; tokio exige un fd non-bloquant à `from_std` (d'où `set_nonblocking`), et la
        // conversion a lieu dans le fil serveur, contexte du runtime présent.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local");
        listener.set_nonblocking(true).expect("mode non-bloquant");
        let addr = listener.local_addr().expect("adresse locale");
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime du serveur");
            runtime.block_on(async move {
                let tokio_listener = tokio::net::TcpListener::from_std(listener).expect("passage à tokio");
                let app = Router::new().route(
                    "/v1/systemone",
                    post(|| async {
                        (
                            StatusCode::OK,
                            "{\"model\":\"m\",\"answers\":{\"q\":{\"noul\":true}}}",
                        )
                            .into_response()
                    }),
                );
                let _ = axum::serve(tokio_listener, app).await;
            });
        });
        let engine = engine_with(systemone_module(client_on(format!("http://{addr}")), "m"));
        let out = engine
            .eval::<Dynamic>(
                "let r1 = systemone::ask(\"s\", #{q: systemone::noul(\"Oui ?\")}); \
                 let r2 = systemone::ask(\"s\", #{q: systemone::noul(\"Non ?\")}); \
                 r1.q.noul == true && r2.q.noul == true",
            )
            .expect("les deux appels réussissent hors de tout runtime");
        assert!(out.cast::<bool>(), "les deux réponses sont lues");
    }

    /// « Sous `metadata`, les fonctions portent commentaire et noms de paramètres »
    /// (`module.sdd`, `Must`) : une entrée par inscription (`noul` a deux arités, `choice` et
    /// `score` une seule), toutes commentées, nommées, avec un type de retour nommé.
    #[cfg(feature = "metadata")]
    #[test]
    fn fonctions_documentees_sous_metadata() {
        let engine = engine_with(systemone_module(
            client_on(format!("http://127.0.0.1:{}", closed_port())),
            "m",
        ));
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
        for nom in ["ask", "noul", "choice", "score"] {
            let entrees: Vec<_> = documentees.iter().filter(|(n, _, _, _)| n == nom).collect();
            assert!(
                !entrees.is_empty(),
                "{nom} absente des métadonnées : {documentees:?}"
            );
            for (_, params, commentaires, retour) in entrees {
                assert!(*commentaires > 0, "{nom} doit porter un commentaire /// non vide");
                assert!(
                    !params.is_empty(),
                    "{nom} doit nommer ses paramètres : {params:?}"
                );
                assert_eq!(retour, "map", "{nom} doit nommer son type de retour");
            }
        }
        let ask = documentees
            .iter()
            .find(|(n, _, _, _)| n == "ask")
            .expect("ask est présente");
        let joints = ask.1.join(",");
        assert!(
            joints.contains("state") && joints.contains("questions"),
            "les paramètres de ask sont nommés : {joints}"
        );
    }
}
