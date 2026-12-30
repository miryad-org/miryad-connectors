//! Crate d'intégration rattachée à `src/stablediffusion/client.sdd` (`Can modify`) : exerce
//! `StableDiffusionClient::generate` et `StableDiffusionClient::edit` contre un serveur HTTP
//! local (axum, `127.0.0.1:0`, port éphémère) qui joue le rôle de `sd-server`. Aucun accès
//! réseau externe.
//!
//! Lancement : `cargo test --no-default-features --features stablediffusion --test stablediffusion_client`.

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
#![cfg(feature = "stablediffusion")]

use std::error::Error as _;
use std::sync::Arc;
use std::sync::Mutex;

use axum::Router;
use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::Uri;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::post;
use base64::Engine as _;
use miryad_connectors::stablediffusion::ImageFormat;
use miryad_connectors::stablediffusion::ImageParams;
use miryad_connectors::stablediffusion::StableDiffusionClient;
use miryad_connectors::stablediffusion::StableDiffusionConfig;
use miryad_connectors::stablediffusion::StableDiffusionError;
use serde_json::Value;
use serde_json::json;

/// Requête reçue par le serveur local, telle qu'elle est arrivée sur le fil.
#[derive(Debug, Clone)]
struct Captured {
    method: String,
    path: String,
    authorization: Option<String>,
    content_type: Option<String>,
    body: Vec<u8>,
}

/// Journal partagé des requêtes reçues par un serveur local.
#[derive(Debug, Clone, Default)]
struct Recorder {
    requests: Arc<Mutex<Vec<Captured>>>,
}

impl Recorder {
    fn record(&self, method: &Method, uri: &Uri, headers: &HeaderMap, body: &Bytes) {
        let authorization = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let captured = Captured {
            method: method.to_string(),
            path: uri.path().to_string(),
            authorization,
            content_type,
            body: body.to_vec(),
        };
        self.requests.lock().unwrap().push(captured);
    }

    fn all(&self) -> Vec<Captured> {
        self.requests.lock().unwrap().clone()
    }
}

/// Lance un routeur axum sur `127.0.0.1:0` et renvoie son URL de base (`http://127.0.0.1:PORT`).
async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{addr}")
}

/// Serveur qui enregistre chaque requête dans `recorder` et répond `status` + `body` brut.
fn fixed_server(recorder: Recorder, status: StatusCode, body: &'static str) -> Router {
    Router::new().route(
        "/v1/images/generations",
        post(
            move |method: Method, uri: Uri, headers: HeaderMap, payload: Bytes| {
                let recorder = recorder.clone();
                async move {
                    recorder.record(&method, &uri, &headers, &payload);
                    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
                }
            },
        ),
    )
}

/// Serveur de la route d'édition : enregistre chaque requête et répond une image valide.
fn edits_server(recorder: Recorder) -> Router {
    let body: &'static str = Box::leak(one_image_body(&[9, 9]).into_boxed_str());
    Router::new().route(
        "/v1/images/edits",
        post(
            move |method: Method, uri: Uri, headers: HeaderMap, payload: Bytes| {
                let recorder = recorder.clone();
                async move {
                    recorder.record(&method, &uri, &headers, &payload);
                    (StatusCode::OK, [(header::CONTENT_TYPE, "application/json")], body).into_response()
                }
            },
        ),
    )
}

/// Corps de réponse valide : une image dont les octets sont `bytes`, encodée en `b64_json`.
fn one_image_body(bytes: &[u8]) -> String {
    json!({"data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(bytes)}]}).to_string()
}

/// Client configuré sur `base_url` avec timeout par défaut, clé optionnelle et modèle absent.
fn client_for(base_url: &str, api_key: Option<&str>) -> StableDiffusionClient {
    let mut config = StableDiffusionConfig::new(base_url);
    config.api_key = api_key.map(str::to_string);
    config.timeout_secs = 5;
    StableDiffusionClient::new(config).expect("configuration de test valide")
}

/// Une partie `multipart/form-data` reçue par le serveur local.
#[derive(Debug, Clone)]
struct MultipartPart {
    name: String,
    filename: Option<String>,
    bytes: Vec<u8>,
}

/// Découpe un corps `multipart/form-data` en ses parties. Analyse volontairement minimale :
/// `name` et `filename` lus dans `Content-Disposition`, octets rendus tels quels (aucun UTF-8
/// supposé dans les données d'image).
fn parse_multipart(content_type: &str, body: &[u8]) -> Vec<MultipartPart> {
    let boundary = content_type
        .split_once("boundary=")
        .map(|(_, value)| value.trim().to_string())
        .expect("en-tête multipart portant un boundary");
    let delimiter = format!("--{boundary}").into_bytes();
    let mut parts = Vec::new();
    let mut rest: &[u8] = body;
    while let Some(pos) = find_slice(rest, &delimiter) {
        let chunk = &rest[..pos];
        rest = &rest[pos + delimiter.len()..];
        if rest.starts_with(b"\r\n") {
            rest = &rest[2..];
        }
        if chunk.is_empty() {
            continue; // préambule avant le premier délimiteur
        }
        // `chunk` = en-têtes + données, terminé par le `\r\n` de séparation.
        let chunk = chunk.strip_suffix(b"\r\n").unwrap_or(chunk);
        let separation = find_slice(chunk, b"\r\n\r\n").expect("en-têtes terminés");
        let head = std::str::from_utf8(&chunk[..separation]).expect("en-têtes en UTF-8");
        let data = &chunk[separation + 4..];
        let mut name = None;
        let mut filename = None;
        for ligne in head.split("\r\n") {
            let (cle, valeur) = ligne.split_once(':').expect("en-tête avec valeur");
            if cle.trim().eq_ignore_ascii_case("content-disposition") {
                name = valeur_quotee(valeur, "name");
                filename = valeur_quotee(valeur, "filename");
            }
        }
        parts.push(MultipartPart {
            name: name.expect("partie nommée"),
            filename,
            bytes: data.to_vec(),
        });
        if rest.starts_with(b"--") {
            break; // délimiteur final
        }
    }
    parts
}

/// Première occurrence de `needle` dans `haystack`, en index d'octets.
fn find_slice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|fenetre| fenetre == needle)
}

/// Valeur entre guillemets d'un attribut `Content-Disposition` (`name`, `filename`). La
/// recherche écarte les correspondances internes, par exemple `name=` dans `filename=`.
fn valeur_quotee(entete: &str, cle: &str) -> Option<String> {
    let motif = format!("{cle}=\"");
    let mut curseur = 0;
    while let Some(relatif) = entete[curseur..].find(&motif) {
        let debut = curseur + relatif;
        let prefixe_separe = entete[..debut]
            .chars()
            .next_back()
            .is_some_and(|dernier| dernier.is_alphanumeric() || dernier == '-');
        if !prefixe_separe {
            let reste = &entete[debut + motif.len()..];
            let fin = reste.find('"')?;
            return Some(reste[..fin].to_string());
        }
        curseur = debut + motif.len();
    }
    None
}

/// Scenario « generate envoie le JSON attendu et rend les octets » : corps reçu exactement
/// `{"prompt":..,"n":1,"size":"512x512"}` (pas de `output_format` ni `model` non fournis),
/// octets rendus ceux de l'image ; avec une clé, le Bearer part (règles `SystemOneClient`).
#[tokio::test]
async fn generate_envoie_le_json_attendu_et_rend_les_octets() {
    let recorder = Recorder::default();
    let image: Vec<u8> = vec![0xDE, 0xAD, 0xBE, 0xEF];
    let server = fixed_server(
        recorder.clone(),
        StatusCode::OK,
        Box::leak(one_image_body(&image).into_boxed_str()),
    );
    let base = spawn(server).await;
    let client = client_for(&base, Some("k"));

    let mut params = ImageParams::new("un chat");
    params.n = Some(1);
    params.size = Some((512, 512));
    let response = client.generate(&params).await.expect("generate doit réussir");

    let received = recorder.all();
    assert_eq!(received.len(), 1, "une seule requête attendue");
    let sent = &received[0];
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.path, "/v1/images/generations");
    assert_eq!(sent.authorization.as_deref(), Some("Bearer k"));
    let body: Value = serde_json::from_slice(&sent.body).expect("corps JSON");
    assert_eq!(
        body,
        json!({"prompt": "un chat", "n": 1, "size": "512x512"}),
        "corps reçu inattendu"
    );
    assert_eq!(response.images, vec![image], "octets d'image rendus");
    assert_eq!(response.output_format, ImageFormat::Png, "format par défaut");
}

/// Scenario « les réglages deviennent un bloc unique » : `seed = 7` et `steps = 20` portent un
/// seul bloc `<sd_cpp_extra_args>` en fin de prompt, avec exactement les clés fournies.
#[tokio::test]
async fn les_reglages_deviennent_un_bloc_unique() {
    let recorder = Recorder::default();
    let server = fixed_server(
        recorder.clone(),
        StatusCode::OK,
        Box::leak(one_image_body(&[1, 2, 3]).into_boxed_str()),
    );
    let base = spawn(server).await;
    let client = client_for(&base, None);

    let mut params = ImageParams::new("un chat");
    params.seed = Some(7);
    params.steps = Some(20);
    client.generate(&params).await.expect("generate doit réussir");

    let received = recorder.all();
    assert_eq!(received.len(), 1);
    let body: Value = serde_json::from_slice(&received[0].body).expect("corps JSON");
    let prompt = body["prompt"].as_str().expect("prompt texte");
    let prefix = "un chat ";
    assert!(prompt.starts_with(prefix), "prompt altéré en tête : {prompt}");
    let rest = &prompt[prefix.len()..];
    assert!(rest.starts_with("<sd_cpp_extra_args>"), "bloc absent : {rest}");
    assert!(
        rest.ends_with("</sd_cpp_extra_args>"),
        "bloc non terminé : {rest}"
    );
    let block: Value = serde_json::from_str(
        rest.strip_prefix("<sd_cpp_extra_args>")
            .and_then(|s| s.strip_suffix("</sd_cpp_extra_args>"))
            .expect("bloc délimité"),
    )
    .expect("bloc JSON");
    let keys = block.as_object().expect("bloc objet").keys();
    let mut keys: Vec<&str> = keys.map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["sample_params", "seed"], "clés du bloc inattendues");
    assert_eq!(block["seed"], json!(7));
    let sample_params = block["sample_params"].as_object().expect("sample_params objet");
    let mut sample_keys: Vec<&str> = sample_params.keys().map(String::as_str).collect();
    sample_keys.sort_unstable();
    assert_eq!(sample_keys, ["sample_steps"], "seule clé fournie attendue");
    assert_eq!(sample_params["sample_steps"], json!(20));
}

/// Scenario « un bloc écrit à la main est refusé » : `sd_cpp_extra_args` dans `prompt` puis dans
/// `negative_prompt` → `InvalidRequest` et aucune requête partie.
#[tokio::test]
async fn un_bloc_ecrit_a_la_main_est_refuse() {
    let recorder = Recorder::default();
    let server = fixed_server(
        recorder.clone(),
        StatusCode::OK,
        Box::leak(one_image_body(&[1]).into_boxed_str()),
    );
    let base = spawn(server).await;
    let client = client_for(&base, None);

    let mut avec_prompt = ImageParams::new("un chat <sd_cpp_extra_args>{\"seed\":1}</sd_cpp_extra_args>");
    avec_prompt.n = Some(1);
    let err = client
        .generate(&avec_prompt)
        .await
        .expect_err("un prompt porteur de bloc doit être refusé");
    assert!(
        matches!(err, StableDiffusionError::InvalidRequest(_)),
        "reçu {err:?}"
    );

    let mut avec_negative = ImageParams::new("un chat");
    avec_negative.n = Some(1);
    avec_negative.negative_prompt = Some("sd_cpp_extra_args au pied".to_string());
    let err = client
        .generate(&avec_negative)
        .await
        .expect_err("un negative_prompt porteur de bloc doit être refusé");
    assert!(
        matches!(err, StableDiffusionError::InvalidRequest(_)),
        "reçu {err:?}"
    );

    assert!(recorder.all().is_empty(), "aucune requête ne doit partir");
}

/// Scenario « les plafonds sont des refus » : `n`, un côté, `steps`, `cfg` hors plafond puis
/// des images au-delà de `max_input_bytes` → `InvalidRequest` et aucune requête partie.
#[tokio::test]
async fn les_plafonds_sont_des_refus() {
    let recorder = Recorder::default();
    let server = fixed_server(
        recorder.clone(),
        StatusCode::OK,
        Box::leak(one_image_body(&[1]).into_boxed_str()),
    );
    let base = spawn(server).await;
    let client = client_for(&base, None);

    // Plafonds par défaut : max_n = 4, max_side = 2048, max_steps = 50.
    let cas: Vec<(ImageParams, &str)> = vec![
        (avec_n(0), "n nul"),
        (avec_n(5), "n au-delà de max_n"),
        (avec_taille(0, 512), "largeur nulle"),
        (avec_taille(512, 0), "hauteur nulle"),
        (avec_taille(2049, 512), "largeur au-delà de max_side"),
        (avec_taille(512, 2049), "hauteur au-delà de max_side"),
        (avec_steps(0), "steps nuls"),
        (avec_steps(51), "steps au-delà de max_steps"),
        (avec_cfg(f64::NAN), "cfg non fini (NaN)"),
        (avec_cfg(f64::INFINITY), "cfg non fini (infini)"),
    ];
    for (params, libelle) in cas {
        let err = client
            .generate(&params)
            .await
            .expect_err(&format!("{libelle} doit être refusé"));
        assert!(
            matches!(err, StableDiffusionError::InvalidRequest(_)),
            "{libelle} : InvalidRequest attendu, reçu {err:?}"
        );
    }

    // Images au-delà de leur plafond : client restreint sur `max_input_bytes`.
    let mut restreint_config = StableDiffusionConfig::new(&base);
    restreint_config.timeout_secs = 5;
    restreint_config.max_input_bytes = 4;
    let restreint = StableDiffusionClient::new(restreint_config).expect("configuration de test valide");
    let err = restreint
        .edit(&ImageParams::new("un chat"), &[vec![1, 2, 3, 4, 5]], None)
        .await
        .expect_err("des images au-delà du plafond doivent être refusées");
    assert!(
        matches!(err, StableDiffusionError::InvalidRequest(_)),
        "images au-delà du plafond : InvalidRequest attendu, reçu {err:?}"
    );
    // Le masque compte dans le total d'entrée.
    let err = restreint
        .edit(&ImageParams::new("un chat"), &[vec![1, 2]], Some(&[1, 2, 3]))
        .await
        .expect_err("images et masque au-delà du plafond doivent être refusés");
    assert!(
        matches!(err, StableDiffusionError::InvalidRequest(_)),
        "masque au-delà du plafond : InvalidRequest attendu, reçu {err:?}"
    );

    assert!(recorder.all().is_empty(), "aucune requête ne doit partir");
}

fn avec_n(n: u32) -> ImageParams {
    let mut params = ImageParams::new("un chat");
    params.n = Some(n);
    params
}

fn avec_taille(largeur: u32, hauteur: u32) -> ImageParams {
    let mut params = ImageParams::new("un chat");
    params.size = Some((largeur, hauteur));
    params
}

fn avec_steps(steps: u32) -> ImageParams {
    let mut params = ImageParams::new("un chat");
    params.steps = Some(steps);
    params
}

fn avec_cfg(cfg: f64) -> ImageParams {
    let mut params = ImageParams::new("un chat");
    params.cfg = Some(cfg);
    params
}

/// Scenario « les réponses hors contrat sont refusées » : `data` vide, `b64_json` absent,
/// `b64_json` illisible, corps au-delà de `max_response_bytes` → chacun `InvalidResponse`.
#[tokio::test]
async fn les_reponses_hors_contrat_sont_refusees() {
    let cas: [(&str, StatusCode, &'static str); 3] = [
        ("data vide", StatusCode::OK, r#"{"data":[]}"#),
        (
            "b64_json absent",
            StatusCode::OK,
            r#"{"data":[{"queue_index":0}]}"#,
        ),
        (
            "b64_json illisible",
            StatusCode::OK,
            r#"{"data":[{"b64_json":"pas-du-base64!!!"}]}"#,
        ),
    ];
    for (libelle, status, body) in cas {
        let server = fixed_server(Recorder::default(), status, body);
        let base = spawn(server).await;
        let client = client_for(&base, None);
        let err = client
            .generate(&ImageParams::new("un chat"))
            .await
            .expect_err(&format!("{libelle} : réponse hors contrat"));
        assert!(
            matches!(err, StableDiffusionError::InvalidResponse(_)),
            "{libelle} : InvalidResponse attendu, reçu {err:?}"
        );
    }

    // Corps au-delà de max_response_bytes : serveur valide, plafond de test minuscule.
    let grand = one_image_body(&vec![7u8; 4096]);
    let server = fixed_server(
        Recorder::default(),
        StatusCode::OK,
        Box::leak(grand.into_boxed_str()),
    );
    let base = spawn(server).await;
    let mut config = StableDiffusionConfig::new(&base);
    config.timeout_secs = 5;
    config.max_response_bytes = 64;
    let client = StableDiffusionClient::new(config).expect("configuration de test valide");
    let err = client
        .generate(&ImageParams::new("un chat"))
        .await
        .expect_err("un corps au-delà du plafond doit être refusé");
    assert!(
        matches!(err, StableDiffusionError::InvalidResponse(_)),
        "plafond de réponse : InvalidResponse attendu, reçu {err:?}"
    );
}

/// Scenario « une réponse mal formée n'est jamais recopiée » : `{"data":"SENTINELLE"}` puis
/// `{"data":["SENTINELLE"]}` → chacun `InvalidResponse`, et ni son message ni son `Debug` ne
/// contiennent `SENTINELLE` (aucun extrait du corps, aucun message `serde`).
#[tokio::test]
async fn une_reponse_mal_formee_n_est_jamais_recopie() {
    for body in [r#"{"data":"SENTINELLE"}"#, r#"{"data":["SENTINELLE"]}"#] {
        let server = fixed_server(Recorder::default(), StatusCode::OK, body);
        let base = spawn(server).await;
        let client = client_for(&base, None);
        let err = client
            .generate(&ImageParams::new("un chat"))
            .await
            .expect_err("une réponse mal formée doit être refusée");
        assert!(
            matches!(err, StableDiffusionError::InvalidResponse(_)),
            "InvalidResponse attendu, reçu {err:?}"
        );
        let rendered = err.to_string();
        assert!(
            !rendered.contains("SENTINELLE"),
            "fuite du corps dans le message : {rendered}"
        );
        let rendered = format!("{err:?}");
        assert!(
            !rendered.contains("SENTINELLE"),
            "fuite du corps dans le Debug : {rendered}"
        );
    }
}

/// Scenario « erreurs de statut et secrets » : un `400` porte son corps en `Status` ; un port
/// fermé avec `base_url` à identifiants et une clé rend `Transport` sans jamais exposer le
/// mot de passe ni la clé (`Debug`, message, `source()`).
#[tokio::test]
async fn erreurs_de_statut_et_secrets() {
    let server = fixed_server(
        Recorder::default(),
        StatusCode::BAD_REQUEST,
        r#"{"error":"refus"}"#,
    );
    let base = spawn(server).await;
    let client = client_for(&base, Some("k"));
    let err = client
        .generate(&ImageParams::new("un chat"))
        .await
        .expect_err("un 400 doit être une erreur");
    match &err {
        StableDiffusionError::Status { status, body } => {
            assert_eq!(*status, 400);
            assert_eq!(body, r#"{"error":"refus"}"#, "corps porteur attendu");
        }
        other => panic!("Status attendu, reçu {other:?}"),
    }

    // Port fermé garanti : bind puis drop du listener.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let config = StableDiffusionConfig {
        base_url: format!("http://u:secretpw@{addr}"),
        api_key: Some("secretcle".to_string()),
        ..StableDiffusionConfig::new("http://exemple.invalid")
    };
    let rendered = format!("{config:?}");
    assert!(
        !rendered.contains("secretpw") && !rendered.contains("secretcle"),
        "fuite dans le Debug de la configuration : {rendered}"
    );
    let client = StableDiffusionClient::new(config).expect("configuration de test valide");
    let err = client
        .generate(&ImageParams::new("un chat"))
        .await
        .expect_err("un port fermé doit échouer en transport");
    assert!(matches!(err, StableDiffusionError::Transport(_)), "reçu {err:?}");
    let rendered = err.to_string();
    assert!(
        !rendered.contains("secretpw") && !rendered.contains("secretcle"),
        "fuite dans le message : {rendered}"
    );
    let rendered = format!("{err:?}");
    assert!(
        !rendered.contains("secretpw") && !rendered.contains("secretcle"),
        "fuite dans le Debug : {rendered}"
    );
    let mut cause = err.source();
    while let Some(erreur) = cause {
        let rendered = erreur.to_string();
        assert!(
            !rendered.contains("secretpw") && !rendered.contains("secretcle"),
            "fuite dans la chaîne source() : {rendered}"
        );
        cause = erreur.source();
    }
}

/// Scenario « edit envoie un formulaire multipart » : deux parties `image[]` (avec nom de
/// fichier), une `mask` et le champ `prompt` sur `POST /v1/images/edits`.
#[tokio::test]
async fn edit_envoie_un_formulaire_multipart() {
    let recorder = Recorder::default();
    let server = edits_server(recorder.clone());
    let base = spawn(server).await;
    let client = client_for(&base, None);

    let premiere: Vec<u8> = vec![0xDE, 0xAD];
    let seconde: Vec<u8> = vec![0xBE, 0xEF];
    let masque: Vec<u8> = vec![1, 2, 3];
    let reponse = client
        .edit(
            &ImageParams::new("un chat"),
            &[premiere.clone(), seconde.clone()],
            Some(&masque),
        )
        .await
        .expect("edit doit réussir");

    let received = recorder.all();
    assert_eq!(received.len(), 1, "une seule requête attendue");
    let sent = &received[0];
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.path, "/v1/images/edits");
    let content_type = sent.content_type.as_deref().expect("content-type reçu");
    assert!(
        content_type.starts_with("multipart/form-data"),
        "multipart attendu, reçu {content_type}"
    );

    let parties = parse_multipart(content_type, &sent.body);
    let images: Vec<Vec<u8>> = parties
        .iter()
        .filter(|partie| partie.name == "image[]")
        .map(|partie| partie.bytes.clone())
        .collect();
    assert_eq!(
        images,
        vec![premiere, seconde],
        "deux parties `image[]` dans l'ordre attendu"
    );
    for partie in parties.iter().filter(|partie| partie.name == "image[]") {
        assert!(partie.filename.is_some(), "partie `image[]` sans nom de fichier");
    }
    let masques: Vec<Vec<u8>> = parties
        .iter()
        .filter(|partie| partie.name == "mask")
        .map(|partie| partie.bytes.clone())
        .collect();
    assert_eq!(masques, vec![masque], "une partie `mask` attendue");
    let prompts: Vec<Vec<u8>> = parties
        .iter()
        .filter(|partie| partie.name == "prompt")
        .map(|partie| partie.bytes.clone())
        .collect();
    assert_eq!(prompts, vec![b"un chat".to_vec()], "champ `prompt` attendu");

    assert_eq!(reponse.images, vec![vec![9, 9]], "octets de l'image de test");
}

/// Must « `edit` sans image ou en `Webp` » : chacun un refus avant envoi, `InvalidRequest`.
#[tokio::test]
async fn edit_sans_image_ou_en_webp_est_refuse() {
    let recorder = Recorder::default();
    let server = edits_server(recorder.clone());
    let base = spawn(server).await;
    let client = client_for(&base, None);

    let err = client
        .edit(&ImageParams::new("un chat"), &[], None)
        .await
        .expect_err("edit sans image doit être refusé");
    assert!(
        matches!(err, StableDiffusionError::InvalidRequest(_)),
        "edit sans image : InvalidRequest attendu, reçu {err:?}"
    );

    let mut params = ImageParams::new("un chat");
    params.output_format = Some(ImageFormat::Webp);
    let err = client
        .edit(&params, &[vec![1, 2]], None)
        .await
        .expect_err("edit en Webp doit être refusé");
    assert!(
        matches!(err, StableDiffusionError::InvalidRequest(_)),
        "edit en Webp : InvalidRequest attendu, reçu {err:?}"
    );

    assert!(recorder.all().is_empty(), "aucune requête ne doit partir");
}

/// Scenario « un schéma refusé n'est pas recopié » : `base_url = "admintoken:pw@hote"` →
/// `Config` et son message ne contient pas `admintoken` (le schéma fait partie des
/// identifiants de l'URL).
#[test]
fn un_schema_refuse_n_est_pas_recopie() {
    let Err(err) = StableDiffusionClient::new(StableDiffusionConfig::new("admintoken:pw@hote")) else {
        panic!("un schéma refusé doit être refusé en Config");
    };
    assert!(
        matches!(err, StableDiffusionError::Config(_)),
        "Config attendu, reçu {err:?}"
    );
    let rendered = err.to_string();
    assert!(
        !rendered.contains("admintoken"),
        "fuite du schéma dans le message : {rendered}"
    );
}
