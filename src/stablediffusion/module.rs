//! Face Rhai de l'hôte du connecteur d'images (`module.sdd`) : `stablediffusion_module` lie un
//! [`StableDiffusionClient`] et expose au script deux fonctions — `generate` et `edit`, chacune
//! en deux arités — images en `Blob`. Le script ne voit ni l'endpoint, ni la clé, ni le modèle,
//! ni les plafonds : l'hôte les fixe. Aucune inscription globale : l'hôte enregistre le module
//! sous le nom de son choix (`rhai::Engine::register_static_module`).

use rhai::{Array, Blob, Dynamic, FnNamespace, FuncRegistration, Map, Module};

use super::client::ImageFormat;
use super::client::ImageParams;
use super::client::StableDiffusionClient;
use crate::script::{RhaiRes, documented, rhai_err, rhai_err_str};

/// `///` comment and parameter names of `generate` (carried under `metadata` only).
const GENERATE_DOC: &[&str] = &[
    "/// Generate the images of `prompt` (a string) and returns them as an array of `Blob`.",
    "/// Optional `options` map: keys `n`, `size` (`\"LxH\"`), `output_format` (`\"png\"`,",
    "/// `\"jpeg\"`, `\"webp\"`), `seed`, `steps`, `negative_prompt`, `cfg` — an unknown key or a",
    "/// wrong type is a script error naming it. The host caps are enforced (MRD-SDIFFUSION-005);",
    "/// the endpoint, the key and the model are the host's alone.",
];
const GENERATE_PARAMS: &[&str] = &["prompt: string", "array"];
const GENERATE_WITH_OPTIONS_PARAMS: &[&str] = &["prompt: string", "options: map", "array"];

/// `///` comment and parameter names of `edit` (carried under `metadata` only).
const EDIT_DOC: &[&str] = &[
    "/// Edit `images` (a `Blob` or an array of `Blob`) from `prompt` (a string) and returns the",
    "/// results as an array of `Blob`. Optional `options` map: the keys of `generate` plus",
    "/// `mask` (a `Blob`, `edit` only) — an unknown key or a wrong type is a script error naming",
    "/// it. The host caps are enforced (MRD-SDIFFUSION-005); the endpoint, the key and the model",
    "/// are the host's alone.",
];
const EDIT_PARAMS: &[&str] = &["prompt: string", "images: blob|array", "array"];
const EDIT_WITH_OPTIONS_PARAMS: &[&str] = &["prompt: string", "images: blob|array", "options: map", "array"];

/// Host module of the connector: the script functions `generate` and `edit` (two arities each)
/// bound to `client`, registrable by [`rhai::Engine::register_static_module`] under the host's
/// chosen name (`module.sdd`). There is no global registrar by design: a client is bound to one
/// configured instance, with no handle type script-side.
#[cfg_attr(docsrs, doc(cfg(all(feature = "stablediffusion", feature = "rhai"))))]
#[must_use]
pub fn stablediffusion_module(client: StableDiffusionClient) -> Module {
    let mut module = Module::new();
    let generate_client = client.clone();
    let generate_client_with_options = client.clone();
    let edit_client = client.clone();
    let edit_client_with_options = client;
    let _ = documented(
        FuncRegistration::new("generate").with_namespace(FnNamespace::Internal),
        GENERATE_DOC,
        GENERATE_PARAMS,
    )
    .set_into_module(&mut module, move |prompt: String| {
        generate_impl(&generate_client, &prompt, None)
    });
    let _ = documented(
        FuncRegistration::new("generate").with_namespace(FnNamespace::Internal),
        GENERATE_DOC,
        GENERATE_WITH_OPTIONS_PARAMS,
    )
    .set_into_module(&mut module, move |prompt: String, options: Map| {
        generate_impl(&generate_client_with_options, &prompt, Some(&options))
    });
    let _ = documented(
        FuncRegistration::new("edit").with_namespace(FnNamespace::Internal),
        EDIT_DOC,
        EDIT_PARAMS,
    )
    .set_into_module(&mut module, move |prompt: String, images: Dynamic| {
        edit_impl(&edit_client, &prompt, &images, None)
    });
    let _ = documented(
        FuncRegistration::new("edit").with_namespace(FnNamespace::Internal),
        EDIT_DOC,
        EDIT_WITH_OPTIONS_PARAMS,
    )
    .set_into_module(
        &mut module,
        move |prompt: String, images: Dynamic, options: Map| {
            edit_impl(&edit_client_with_options, &prompt, &images, Some(&options))
        },
    );
    module
}

/// `generate(prompt[, options])` : lecture des options avant tout appel, envoi par
/// [`vynil_core::rt::block_on`], rendu d'un tableau de `Blob` (`module.sdd`). Toute erreur —
/// option, client, pont — est une erreur de script avec sa chaîne `source()`, jamais une panique.
fn generate_impl(client: &StableDiffusionClient, prompt: &str, options: Option<&Map>) -> RhaiRes<Array> {
    let (params, _mask) = build_params("generate", prompt, options, false)?;
    // Le script ne peut pas `await` : le pont conduit le client to completion sur le fil appelant
    // — runtime temporaire hors de tout runtime tokio courant (`vynil_core::rt`, `module.sdd`).
    let response = vynil_core::rt::block_on(client.generate(&params))
        .map_err(rhai_err)?
        .map_err(rhai_err)?;
    Ok(blobs_to_array(response.images))
}

/// `edit(prompt, images[, options])` : mêmes étapes que [`generate_impl`], plus les images (un
/// `Blob` ou un tableau de `Blob`) et le masque optionnel (`module.sdd`).
fn edit_impl(
    client: &StableDiffusionClient,
    prompt: &str,
    images: &Dynamic,
    options: Option<&Map>,
) -> RhaiRes<Array> {
    let (params, mask) = build_params("edit", prompt, options, true)?;
    let images = images_from(images)?;
    let response = vynil_core::rt::block_on(client.edit(&params, &images, mask.as_deref()))
        .map_err(rhai_err)?
        .map_err(rhai_err)?;
    Ok(blobs_to_array(response.images))
}

/// Lecture de la map `options` (`module.sdd`) : clés connues de `generate` et `edit`, chacune
/// avec son type ; clé inconnue (ou `mask` hors `edit`) et type faux sont des erreurs de script
/// les nommant, avant qu'aucune requête ne parte. `mask` n'est accepté que pour `edit`.
fn build_params(
    fn_name: &str,
    prompt: &str,
    options: Option<&Map>,
    allow_mask: bool,
) -> RhaiRes<(ImageParams, Option<Blob>)> {
    let mut params = ImageParams::new(prompt);
    let mut mask = None;
    let Some(options) = options else {
        return Ok((params, mask));
    };
    for (key, value) in options {
        let key = key.to_string();
        match key.as_str() {
            "n" => params.n = Some(positive_option(fn_name, "n", value)?),
            "size" => params.size = Some(size_option(value)?),
            "output_format" => params.output_format = Some(format_option(fn_name, value)?),
            "seed" => params.seed = Some(int_option(fn_name, "seed", value)?),
            "steps" => params.steps = Some(positive_option(fn_name, "steps", value)?),
            "negative_prompt" => {
                params.negative_prompt = Some(string_option(fn_name, "negative_prompt", value)?);
            }
            "cfg" => params.cfg = Some(number_option(fn_name, "cfg", value)?),
            "mask" if allow_mask => mask = Some(blob_option(fn_name, "mask", value)?),
            _ => {
                return Err(rhai_err_str(format!(
                    "stablediffusion::{fn_name} : option inconnue ou non permise ici « {key} »"
                )));
            }
        }
    }
    Ok((params, mask))
}

/// Option entière (`seed`) : un entier Rhai, sinon l'erreur nomme l'option (`module.sdd`).
fn int_option(fn_name: &str, key: &str, value: &Dynamic) -> RhaiRes<i64> {
    value.clone().try_cast::<i64>().ok_or_else(|| {
        rhai_err_str(format!(
            "stablediffusion::{fn_name} : l'option « {key} » doit être un entier"
        ))
    })
}

/// Option entière strictement positive (`n`, `steps`) : un entier ≥ 1, sinon l'erreur nomme
/// l'option. Les plafonds de l'hôte restent au client à vérifier (`client.sdd`).
fn positive_option(fn_name: &str, key: &str, value: &Dynamic) -> RhaiRes<u32> {
    let brut = int_option(fn_name, key, value)?;
    u32::try_from(brut).map_err(|_| {
        rhai_err_str(format!(
            "stablediffusion::{fn_name} : l'option « {key} » doit être un entier positif"
        ))
    })
}

/// Option numérique (`cfg`) : entier ou flottant Rhai, sinon l'erreur nomme l'option. La
/// conversion `i64 as f64` peut perdre une précision sans objet : `cfg` est un facteur de
/// guidance de l'ordre de 1 à 20, loin des 2^53 valeurs distinctes d'un `f64`.
#[allow(clippy::cast_precision_loss)]
fn number_option(fn_name: &str, key: &str, value: &Dynamic) -> RhaiRes<f64> {
    if let Some(entier) = value.clone().try_cast::<i64>() {
        return Ok(entier as f64);
    }
    value.clone().try_cast::<f64>().ok_or_else(|| {
        rhai_err_str(format!(
            "stablediffusion::{fn_name} : l'option « {key} » doit être un nombre"
        ))
    })
}

/// Option chaîne (`negative_prompt`) : sinon l'erreur nomme l'option.
fn string_option(fn_name: &str, key: &str, value: &Dynamic) -> RhaiRes<String> {
    value.clone().try_cast::<String>().ok_or_else(|| {
        rhai_err_str(format!(
            "stablediffusion::{fn_name} : l'option « {key} » doit être une chaîne"
        ))
    })
}

/// Option `Blob` (`mask`) : sinon l'erreur nomme l'option.
fn blob_option(fn_name: &str, key: &str, value: &Dynamic) -> RhaiRes<Blob> {
    value.clone().try_cast::<Blob>().ok_or_else(|| {
        rhai_err_str(format!(
            "stablediffusion::{fn_name} : l'option « {key} » doit être un Blob"
        ))
    })
}

/// Option `size` : une chaîne « `LxH` » en deux entiers, sinon l'erreur nomme `size`.
fn size_option(value: &Dynamic) -> RhaiRes<(u32, u32)> {
    let illisible = |texte: &str| {
        rhai_err_str(format!(
            "stablediffusion : l'option « size » doit être une chaîne « LxH », obtenu « {texte} »"
        ))
    };
    let texte = value
        .clone()
        .try_cast::<String>()
        .ok_or_else(|| illisible("(pas une chaîne)"))?;
    let (largeur, hauteur) = texte.split_once('x').ok_or_else(|| illisible(&texte))?;
    let largeur = largeur.parse::<u32>().map_err(|_| illisible(&texte))?;
    let hauteur = hauteur.parse::<u32>().map_err(|_| illisible(&texte))?;
    Ok((largeur, hauteur))
}

/// Option `output_format` : `png`, `jpeg` ou `webp`, sinon l'erreur nomme l'option et le format.
fn format_option(fn_name: &str, value: &Dynamic) -> RhaiRes<ImageFormat> {
    let texte = string_option(fn_name, "output_format", value)?;
    match texte.as_str() {
        "png" => Ok(ImageFormat::Png),
        "jpeg" => Ok(ImageFormat::Jpeg),
        "webp" => Ok(ImageFormat::Webp),
        autre => Err(rhai_err_str(format!(
            "stablediffusion::{fn_name} : format « {autre} » inconnu pour « output_format » (png, jpeg, webp)"
        ))),
    }
}

/// Les `images` du script en octets (`module.sdd`) : un `Blob` seul ou un tableau dont chaque
/// élément est un `Blob` ; sinon l'erreur le dit, sans requête.
fn images_from(value: &Dynamic) -> RhaiRes<Vec<Blob>> {
    if let Some(blob) = value.clone().try_cast::<Blob>() {
        return Ok(vec![blob]);
    }
    if let Some(array) = value.clone().try_cast::<Array>() {
        let mut images = Vec::with_capacity(array.len());
        for (index, element) in array.into_iter().enumerate() {
            let Some(blob) = element.try_cast::<Blob>() else {
                return Err(rhai_err_str(format!(
                    "stablediffusion : l'élément {index} des images doit être un Blob"
                )));
            };
            images.push(blob);
        }
        return Ok(images);
    }
    Err(rhai_err_str(
        "stablediffusion : images attendues sous forme de Blob ou de tableau de Blob".to_string(),
    ))
}

/// Les octets des images en tableau de `Blob` (`module.sdd`, `Must`).
fn blobs_to_array(images: Vec<Blob>) -> Array {
    images.into_iter().map(Dynamic::from_blob).collect()
}

#[cfg(test)]
mod tests {
    use super::stablediffusion_module;
    use crate::stablediffusion::StableDiffusionClient;
    use crate::stablediffusion::StableDiffusionConfig;
    use axum::Router;
    use axum::body::Bytes;
    use axum::http::StatusCode;
    use axum::http::header;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use base64::Engine as _;
    use rhai::Array;
    use rhai::Dynamic;
    use rhai::Engine;
    use rhai::Module;
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    /// Octets de la première image rendue par le serveur de test.
    const PREMIERE: &[u8] = b"premiere-image-de-test";
    /// Octets de la seconde image rendue par le serveur de test (retouche).
    const SECONDE: &[u8] = b"seconde-image-de-test";

    /// Encodage `b64_json` d'un corps de réponse conforme (`client.sdd`).
    fn b64(brut: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(brut)
    }

    /// Corps `2xx` conforme : une entrée `data` par image demandée par défaut.
    fn image_response(brut: &[u8]) -> String {
        json!({"data": [{"b64_json": b64(brut)}]}).to_string()
    }

    /// Port local garanti fermé (bind puis drop du listener) — même motif que
    /// `tests/systemone_client.rs` : toute requête qui y partirait échoue en transport.
    #[cfg(feature = "metadata")]
    fn closed_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local");
        listener.local_addr().expect("adresse locale").port()
    }

    fn client_on(base_url: String) -> StableDiffusionClient {
        StableDiffusionClient::new(StableDiffusionConfig::new(base_url))
            .expect("configuration de test valide")
    }

    fn engine_with(module: Module) -> Engine {
        let mut engine = Engine::new();
        engine.register_static_module("stablediffusion", module.into());
        engine
    }

    /// Scenario « générer puis retoucher » (`module.sdd`) : le script appelle `generate` puis
    /// `edit` sur le `Blob` obtenu, avec un masque — les deux rendent des `Blob` et le serveur
    /// reçoit les octets du premier dans la seconde requête.
    #[tokio::test(flavor = "multi_thread")]
    async fn generer_puis_retoucher() {
        let received = Arc::new(Mutex::new(Vec::new()));
        let recorder = received.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local");
        let addr = listener.local_addr().expect("adresse locale");
        tokio::spawn(async move {
            let app = Router::new()
                .route(
                    "/v1/images/generations",
                    post(|| async {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "application/json")],
                            image_response(PREMIERE),
                        )
                            .into_response()
                    }),
                )
                .route(
                    "/v1/images/edits",
                    post(move |payload: Bytes| {
                        let recorder = recorder.clone();
                        async move {
                            recorder.lock().expect("verrou du journal").push(payload.to_vec());
                            (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "application/json")],
                                image_response(SECONDE),
                            )
                                .into_response()
                        }
                    }),
                );
            let _ = axum::serve(listener, app).await;
        });
        let engine = engine_with(stablediffusion_module(client_on(format!("http://{addr}"))));
        let out = engine
            .eval::<Dynamic>(
                "let masque = stablediffusion::generate(\"masque\")[0]; \
                 let img = stablediffusion::generate(\"un chat\"); \
                 let out = stablediffusion::edit(\"retouche\", img[0], #{mask: masque}); \
                 [img, out]",
            )
            .expect("generate puis edit réussissent");
        let mut groupes = out
            .try_cast::<Array>()
            .expect("le script rend le tableau des deux rendus")
            .into_iter();
        let generated = groupes
            .next()
            .expect("le rendu de generate")
            .try_cast::<Array>()
            .expect("generate rend un tableau de Blob");
        let edited = groupes
            .next()
            .expect("le rendu de edit")
            .try_cast::<Array>()
            .expect("edit rend un tableau de Blob");
        assert_eq!(generated.len(), 1, "une image demandée, une rendue");
        assert_eq!(edited.len(), 1, "une image demandée, une rendue");
        let first = generated.into_iter().next().expect("un Blob");
        assert!(first.is_blob(), "generate rend un Blob");
        assert_eq!(first.into_blob().expect("Blob lisible"), PREMIERE);
        let second = edited.into_iter().next().expect("un Blob");
        assert!(second.is_blob(), "edit rend un Blob");
        assert_eq!(second.into_blob().expect("Blob lisible"), SECONDE);
        let received = received.lock().expect("verrou du journal").clone();
        assert_eq!(received.len(), 1, "une seule retouche attendue");
        let body = received.into_iter().next().expect("une retouche reçue");
        assert!(
            body.windows(PREMIERE.len()).any(|fenetre| fenetre == PREMIERE),
            "le serveur reçoit les octets du premier dans la seconde requête"
        );
    }

    /// Scenario « une option inconnue est refusée » (`module.sdd`) : `#{stpes: 4}` — l'erreur
    /// nomme `stpes` et aucune requête n'est partie.
    #[tokio::test(flavor = "multi_thread")]
    async fn une_option_inconnue_est_refusee() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local");
        let addr = listener.local_addr().expect("adresse locale");
        tokio::spawn(async move {
            let app = Router::new().route(
                "/v1/images/generations",
                post(move || {
                    let counter = counter.clone();
                    async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::OK, image_response(PREMIERE)).into_response()
                    }
                }),
            );
            let _ = axum::serve(listener, app).await;
        });
        let engine = engine_with(stablediffusion_module(client_on(format!("http://{addr}"))));
        let err = engine
            .eval::<Dynamic>("stablediffusion::generate(\"x\", #{stpes: 4})")
            .expect_err("l'option inconnue est refusée");
        assert!(err.to_string().contains("stpes"), "l'erreur nomme stpes : {err}");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "aucune requête ne doit être partie"
        );
    }

    /// Scenario « les plafonds tiennent aussi depuis un script » (`module.sdd`) : `#{n: 100}`
    /// dépasse le plafond par défaut de l'hôte (`max_n = 4`, `client.sdd`) — `MRD-SDIFFUSION-005`,
    /// avant tout envoi.
    #[tokio::test(flavor = "multi_thread")]
    async fn les_plafonds_tiennent_depuis_un_script() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local");
        let addr = listener.local_addr().expect("adresse locale");
        tokio::spawn(async move {
            let app = Router::new().route(
                "/v1/images/generations",
                post(move || {
                    let counter = counter.clone();
                    async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::OK, image_response(PREMIERE)).into_response()
                    }
                }),
            );
            let _ = axum::serve(listener, app).await;
        });
        let engine = engine_with(stablediffusion_module(client_on(format!("http://{addr}"))));
        let err = engine
            .eval::<Dynamic>("stablediffusion::generate(\"x\", #{n: 100})")
            .expect_err("le plafond par défaut tient depuis un script");
        assert!(
            err.to_string().contains("MRD-SDIFFUSION-005"),
            "code d'erreur attendu, obtenu : {err}"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "le plafond refuse avant tout envoi"
        );
    }

    /// Scenario « deux appels successifs hors runtime » (`module.sdd`) : un script exécuté hors
    /// de tout runtime tokio — `#[test]` ordinaire, le serveur sur un autre thread (avec son
    /// propre runtime). Chaque appel passe par `vynil_core::rt::block_on`, qui tient son runtime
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
                    "/v1/images/generations",
                    post(|| async { (StatusCode::OK, image_response(PREMIERE)).into_response() }),
                );
                let _ = axum::serve(tokio_listener, app).await;
            });
        });
        let engine = engine_with(stablediffusion_module(client_on(format!("http://{addr}"))));
        let out = engine
            .eval::<Dynamic>(
                "let a = stablediffusion::generate(\"un\"); \
                 let b = stablediffusion::generate(\"deux\"); \
                 a.len() == 1 && b.len() == 1",
            )
            .expect("les deux appels réussissent hors de tout runtime");
        assert!(out.cast::<bool>(), "les deux appels rendent une image");
    }

    /// « Sous `metadata`, les fonctions portent commentaire et noms de paramètres »
    /// (`module.sdd`, `Must`) : une entrée par inscription (deux arités chacune), toutes
    /// commentées, nommées, avec un type de retour nommé.
    #[cfg(feature = "metadata")]
    #[test]
    fn fonctions_documentees_sous_metadata() {
        let engine = engine_with(stablediffusion_module(client_on(format!(
            "http://127.0.0.1:{}",
            closed_port()
        ))));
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
        for nom in ["generate", "edit"] {
            let entrees: Vec<_> = documentees.iter().filter(|(n, _, _, _)| n == nom).collect();
            assert!(
                !entrees.is_empty(),
                "{nom} absente des métadonnées : {documentees:?}"
            );
            let joints = entrees
                .iter()
                .flat_map(|(_, params, _, _)| params.iter().cloned())
                .collect::<Vec<String>>()
                .join(",");
            assert!(
                joints.contains("prompt"),
                "{nom} doit nommer son paramètre prompt : {joints}"
            );
            if nom == "edit" {
                assert!(
                    joints.contains("images"),
                    "edit doit nommer son paramètre images : {joints}"
                );
            }
            for (_, params, commentaires, retour) in entrees {
                assert!(*commentaires > 0, "{nom} doit porter un commentaire /// non vide");
                assert!(
                    !params.is_empty(),
                    "{nom} doit nommer ses paramètres : {params:?}"
                );
                assert_eq!(retour, "array", "{nom} doit nommer son type de retour");
            }
        }
    }
}
