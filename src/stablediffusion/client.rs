//! Client HTTP vers les routes d'images compatibles OpenAI (`/v1/images/generations`,
//! `/v1/images/edits`) telles que les sert `sd-server`. Contrat : `src/stablediffusion/client.sdd`.
//! Aucun prompt ni aucune image n'est journalisé.

use std::fmt;
use std::time::Duration;
use std::time::Instant;

use base64::Engine as _;
use reqwest::multipart::Form;
use reqwest::multipart::Part;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Map;
use serde_json::Value;

use super::error::StableDiffusionError;

/// Marqueur du bloc d'arguments avancés lu par `sd-server` dans un prompt : sa présence dans
/// `prompt` ou `negative_prompt` est refusée avant envoi (`client.sdd`, DSD `DEC-2`).
const EXTRA_ARGS_MARKER: &str = "sd_cpp_extra_args";
/// Nombre maximal de caractères conservés du corps d'une réponse en erreur (`client.sdd`).
const ERROR_BODY_MAX_CHARS: usize = 512;
/// Octets lus au plus pour un corps d'erreur : 4 octets au plus par caractère, donc 512
/// caractères sont toujours atteints avant cette borne quand le corps est assez long.
const ERROR_BODY_PROBE_BYTES: usize = ERROR_BODY_MAX_CHARS * 4;

/// Format d'image demandé (`client.sdd`) : `png`, `jpeg` ou `webp` sur le fil.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    /// PNG — format retenu par défaut quand aucun n'est demandé.
    Png,
    /// JPEG.
    Jpeg,
    /// WebP — refusé pour `edit`.
    Webp,
}

impl ImageFormat {
    /// Nom sur le fil (`png`, `jpeg`, `webp`), identique à la sérialisation JSON ; sert aux
    /// champs texte du formulaire `edit`, qui n'emprunte pas la sérialisation de `GenerateRequest`.
    fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Webp => "webp",
        }
    }
}

/// Paramètres d'une génération ou d'une retouche (`client.sdd`).
#[derive(Clone)]
pub struct ImageParams {
    /// Description de l'image attendue ; jamais un canal de réglages.
    pub prompt: String,
    /// Nombre d'images demandées ; borné par `max_n`.
    pub n: Option<u32>,
    /// Dimensions demandées (largeur, hauteur) ; chaque côté borné par `max_side`.
    pub size: Option<(u32, u32)>,
    /// Format de sortie demandé ; [`ImageFormat::Png`] si absent.
    pub output_format: Option<ImageFormat>,
    /// Graine du générateur.
    pub seed: Option<i64>,
    /// Nombre de pas d'échantillonnage ; borné par `max_steps`.
    pub steps: Option<u32>,
    /// Description de ce qu'il faut éviter ; soumis aux mêmes refus que `prompt`.
    pub negative_prompt: Option<String>,
    /// Facteur de guidance (CFG) ; doit être fini.
    pub cfg: Option<f64>,
}

impl ImageParams {
    /// Paramètres sans réglage optionnel.
    #[must_use]
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            n: None,
            size: None,
            output_format: None,
            seed: None,
            steps: None,
            negative_prompt: None,
            cfg: None,
        }
    }
}

/// Réponse d'une génération ou d'une retouche (`client.sdd`).
#[derive(Clone)]
pub struct ImageResponse {
    /// Octets décodés de `data[].b64_json`, dans l'ordre du serveur.
    pub images: Vec<Vec<u8>>,
    /// Format de sortie demandé, [`ImageFormat::Png`] si aucun n'a été fourni.
    pub output_format: ImageFormat,
}

/// `client.sdd` : `prompt` et `negative_prompt` réduits à leur longueur en octets, les autres
/// champs tels quels — ni prompt ni octet d'image ne peut fuir par `Debug`.
impl fmt::Debug for ImageParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageParams")
            .field("prompt", &format!("{} octets", self.prompt.len()))
            .field("n", &self.n)
            .field("size", &self.size)
            .field("output_format", &self.output_format)
            .field("seed", &self.seed)
            .field("steps", &self.steps)
            .field(
                "negative_prompt",
                &self
                    .negative_prompt
                    .as_deref()
                    .map(|texte| format!("{} octets", texte.len())),
            )
            .field("cfg", &self.cfg)
            .finish()
    }
}

/// `client.sdd` : `images` réduit à son nombre et ses tailles, `output_format` tel quel — aucun
/// octet d'image ne peut fuir par `Debug`.
impl fmt::Debug for ImageResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tailles = self
            .images
            .iter()
            .map(|image| format!("{} octets", image.len()))
            .collect::<Vec<_>>()
            .join(", ");
        f.debug_struct("ImageResponse")
            .field("images", &format!("{} images : [{tailles}]", self.images.len()))
            .field("output_format", &self.output_format)
            .finish()
    }
}

/// Configuration du client. Ni `api_key` ni les identifiants de `base_url` n'apparaissent dans
/// `Debug` (`client.sdd`).
pub struct StableDiffusionConfig {
    /// Racine de l'API, sans le chemin `/v1/images/...` (ex. `https://sd.kydah.example`).
    pub base_url: String,
    /// Clé Bearer ; absente, aucun en-tête `Authorization` n'est envoyé.
    pub api_key: Option<String>,
    /// Modèle chargé côté serveur ; absent, aucun champ `model` n'est envoyé.
    pub model: Option<String>,
    /// Délai total de la requête, en secondes ; `0` est refusé à la construction du client.
    pub timeout_secs: u64,
    /// Nombre maximal d'images par demande ; au-delà, refus avant envoi.
    pub max_n: u32,
    /// Côté maximal (largeur ou hauteur) en pixels ; au-delà, refus avant envoi.
    pub max_side: u32,
    /// Nombre maximal de pas d'échantillonnage ; au-delà, refus avant envoi.
    pub max_steps: u32,
    /// Octets maximaux envoyés (images et masque, pour `edit`).
    pub max_input_bytes: usize,
    /// Octets maximaux lus dans une réponse ; au-delà, `InvalidResponse`.
    pub max_response_bytes: usize,
}

impl StableDiffusionConfig {
    /// Configuration sans clé ni modèle, avec un délai de 300 secondes et les plafonds par
    /// défaut : `max_n = 4`, `max_side = 2048`, `max_steps = 50`, 20 Mio d'entrée, 64 Mio de
    /// réponse.
    #[must_use]
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            api_key: None,
            model: None,
            timeout_secs: 300,
            max_n: 4,
            max_side: 2048,
            max_steps: 50,
            max_input_bytes: 20 * 1024 * 1024,
            max_response_bytes: 64 * 1024 * 1024,
        }
    }
}

impl fmt::Debug for StableDiffusionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StableDiffusionConfig")
            .field("base_url", &crate::redact::display_url(&self.base_url))
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("model", &self.model)
            .field("timeout_secs", &self.timeout_secs)
            .field("max_n", &self.max_n)
            .field("max_side", &self.max_side)
            .field("max_steps", &self.max_steps)
            .field("max_input_bytes", &self.max_input_bytes)
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

/// Corps de `POST /v1/images/generations`, sérialisé tel quel (`client.sdd`) : les champs
/// absents sont omis.
#[derive(Serialize)]
struct GenerateRequest<'a> {
    /// Prompt envoyé, bloc `<sd_cpp_extra_args>` compris.
    prompt: String,
    /// Nombre d'images demandées.
    #[serde(skip_serializing_if = "Option::is_none")]
    n: Option<u32>,
    /// Dimensions au format `LxH`.
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<String>,
    /// Format de sortie demandé.
    #[serde(skip_serializing_if = "Option::is_none")]
    output_format: Option<ImageFormat>,
    /// Modèle chargé côté serveur, s'il est configuré.
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
}

/// Corps de réponse `2xx` : la seule forme que le client accepte (`client.sdd`).
#[derive(Deserialize)]
struct GenerationPayload {
    /// Images rendues, dans l'ordre du serveur.
    data: Vec<GenerationEntry>,
}

/// Une entrée de `data`.
#[derive(Deserialize)]
struct GenerationEntry {
    /// Image encodée ; absente, la réponse est hors contrat.
    #[serde(default)]
    b64_json: Option<String>,
}

/// Client HTTP des routes d'images. Sans état hors son pool `reqwest`.
#[derive(Clone)]
pub struct StableDiffusionClient {
    http: reqwest::Client,
    url: reqwest::Url,
    edits_url: reqwest::Url,
    model: Option<String>,
    max_n: u32,
    max_side: u32,
    max_steps: u32,
    max_input_bytes: usize,
    max_response_bytes: usize,
}

impl StableDiffusionClient {
    /// Construit le client à partir de sa configuration.
    ///
    /// # Errors
    ///
    /// `StableDiffusionError::Config` si `base_url` n'est pas une URL `http`/`https` valide ou
    /// si `timeout_secs` vaut `0` — mêmes règles que `SystemOneClient::new`.
    pub fn new(config: StableDiffusionConfig) -> Result<Self, StableDiffusionError> {
        let StableDiffusionConfig {
            base_url,
            api_key,
            model,
            timeout_secs,
            max_n,
            max_side,
            max_steps,
            max_input_bytes,
            max_response_bytes,
        } = config;
        if timeout_secs == 0 {
            return Err(StableDiffusionError::Config(
                "timeout_secs doit être supérieur à 0".to_string(),
            ));
        }
        let base = base_url.trim_end_matches('/');
        let mut url = reqwest::Url::parse(&format!("{base}/v1/images/generations"))
            .map_err(|err| StableDiffusionError::Config(format!("base_url invalide : {err}")))?;
        let mut edits_url = reqwest::Url::parse(&format!("{base}/v1/images/edits"))
            .map_err(|err| StableDiffusionError::Config(format!("base_url invalide : {err}")))?;
        if !matches!(url.scheme(), "http" | "https") {
            // Le schéma refusé n'est pas recopié (`client.sdd`) : il fait partie des
            // identifiants de `base_url`.
            return Err(StableDiffusionError::Config(
                "schéma refusé, http ou https attendu".to_string(),
            ));
        }
        if api_key.is_some() {
            // `client.sdd` (règles `SystemOneClient`) : avec une clé, un seul en-tête
            // `Authorization` part, le Bearer ; les identifiants de l'URL sont retirés des deux
            // routes pour qu'ils ne partent pas en `Basic`.
            let _ = url.set_username("");
            let _ = url.set_password(None);
            let _ = edits_url.set_username("");
            let _ = edits_url.set_password(None);
        }
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(key) = api_key.as_deref() {
            let mut value =
                reqwest::header::HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| {
                    StableDiffusionError::Config("clé API non transportable en en-tête".to_string())
                })?;
            value.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .redirect(reqwest::redirect::Policy::none())
            .default_headers(headers)
            .build()
            .map_err(|err| StableDiffusionError::Config(format!("client HTTP : {err}")))?;
        Ok(Self {
            http,
            url,
            edits_url,
            model,
            max_n,
            max_side,
            max_steps,
            max_input_bytes,
            max_response_bytes,
        })
    }

    /// Envoie une requête `POST /v1/images/generations` et rend les octets des images.
    ///
    /// # Errors
    ///
    /// `InvalidRequest` pour un paramètre hors contrat (refus avant tout envoi), `Transport`
    /// pour un échec réseau ou un délai dépassé, `Status` pour un statut hors `2xx` (corps
    /// tronqué à 512 caractères), `InvalidResponse` pour un `2xx` hors contrat ou dépassant
    /// `max_response_bytes`.
    pub async fn generate(&self, params: &ImageParams) -> Result<ImageResponse, StableDiffusionError> {
        self.validate_params(params)?;
        let request = GenerateRequest {
            prompt: sent_prompt(params)?,
            n: params.n,
            size: params
                .size
                .map(|(largeur, hauteur)| format!("{largeur}x{hauteur}")),
            output_format: params.output_format,
            model: self.model.as_deref(),
        };
        self.send_and_decode(self.http.post(self.url.clone()).json(&request), params)
            .await
    }

    /// Envoie une retouche en `POST /v1/images/edits` (`multipart/form-data`) : les mêmes
    /// champs texte que [`StableDiffusionClient::generate`], une partie `image[]` par image et
    /// une partie `mask` si le masque est fourni.
    ///
    /// # Errors
    ///
    /// Les mêmes codes que [`StableDiffusionClient::generate`], plus `InvalidRequest` refusé
    /// avant tout envoi : aucune image fournie, format de sortie `Webp` ou images et masque
    /// dépassant ensemble `max_input_bytes`.
    pub async fn edit(
        &self,
        params: &ImageParams,
        images: &[Vec<u8>],
        mask: Option<&[u8]>,
    ) -> Result<ImageResponse, StableDiffusionError> {
        self.validate_params(params)?;
        if images.is_empty() {
            return Err(StableDiffusionError::InvalidRequest(
                "edit sans image".to_string(),
            ));
        }
        if params.output_format == Some(ImageFormat::Webp) {
            return Err(StableDiffusionError::InvalidRequest(
                "edit refusé en Webp".to_string(),
            ));
        }
        let mut total = 0usize;
        for image in images {
            total = total.saturating_add(image.len());
        }
        if let Some(masque) = mask {
            total = total.saturating_add(masque.len());
        }
        if total > self.max_input_bytes {
            return Err(StableDiffusionError::InvalidRequest(format!(
                "{total} octets envoyés au-delà du plafond de {}",
                self.max_input_bytes
            )));
        }
        let mut form = Form::new().text("prompt", sent_prompt(params)?);
        if let Some(n) = params.n {
            form = form.text("n", n.to_string());
        }
        if let Some((largeur, hauteur)) = params.size {
            form = form.text("size", format!("{largeur}x{hauteur}"));
        }
        if let Some(format) = params.output_format {
            form = form.text("output_format", format.as_str());
        }
        if let Some(modelle) = self.model.as_deref() {
            form = form.text("model", modelle.to_string());
        }
        for image in images {
            form = form.part("image[]", Part::bytes(image.clone()).file_name("image.png"));
        }
        if let Some(masque) = mask {
            form = form.part("mask", Part::bytes(masque.to_vec()));
        }
        self.send_and_decode(self.http.post(self.edits_url.clone()).multipart(form), params)
            .await
    }

    /// Envoie la requête construite puis décode la réponse, parties communes à `generate` et
    /// `edit` (`client.sdd`) : statut hors `2xx` → `Status` (corps tronqué à 512 caractères),
    /// corps borné par `max_response_bytes`, `data` conforme, octets décodés de `b64_json`.
    async fn send_and_decode(
        &self,
        builder: reqwest::RequestBuilder,
        params: &ImageParams,
    ) -> Result<ImageResponse, StableDiffusionError> {
        let started = Instant::now();
        let request = builder
            .build()
            .map_err(|err| StableDiffusionError::Transport(err.without_url()))?;
        let display_url = crate::redact::display_url(request.url().as_str());
        tracing::debug!(url = %display_url, "requête d'images");
        let response = self
            .http
            .execute(request)
            .await
            .map_err(|err| StableDiffusionError::Transport(err.without_url()))?;
        let status = response.status();
        tracing::debug!(
            url = %display_url,
            status = status.as_u16(),
            elapsed = ?started.elapsed(),
            "réponse du serveur d'images"
        );
        if !status.is_success() {
            let body = read_error_body(response).await.unwrap_or_default();
            return Err(StableDiffusionError::Status {
                status: status.as_u16(),
                body,
            });
        }
        let bytes = read_body_capped(response, self.max_response_bytes).await?;
        // Ni le message `serde` ni aucun extrait du corps ne sont recopiés (`client.sdd`) :
        // le message d'un `InvalidResponse` reste générique.
        let payload: GenerationPayload = serde_json::from_slice(&bytes)
            .map_err(|_| StableDiffusionError::InvalidResponse("corps illisible".to_string()))?;
        if payload.data.is_empty() {
            return Err(StableDiffusionError::InvalidResponse("data vide".to_string()));
        }
        let demandees = params.n.unwrap_or(1);
        if payload.data.len() as u64 > u64::from(demandees) {
            return Err(StableDiffusionError::InvalidResponse(format!(
                "{} images rendues pour {demandees} demandées",
                payload.data.len()
            )));
        }
        let mut images = Vec::with_capacity(payload.data.len());
        for entree in &payload.data {
            let brut = entree
                .b64_json
                .as_deref()
                .ok_or_else(|| StableDiffusionError::InvalidResponse("b64_json absent".to_string()))?;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(brut)
                // L'erreur `base64` porte l'octet refusé : elle n'est pas recopiée (`client.sdd`).
                .map_err(|_| StableDiffusionError::InvalidResponse("b64_json illisible".to_string()))?;
            images.push(decoded);
        }
        Ok(ImageResponse {
            images,
            output_format: params.output_format.unwrap_or(ImageFormat::Png),
        })
    }

    /// Refus avant envoi, partagés par `generate` et `edit` (`client.sdd`) : prompt vide, bloc
    /// `<sd_cpp_extra_args>` écrit à la main, plafonds de l'hôte dépassés.
    fn validate_params(&self, params: &ImageParams) -> Result<(), StableDiffusionError> {
        if params.prompt.is_empty() {
            return Err(StableDiffusionError::InvalidRequest("prompt vide".to_string()));
        }
        if params.prompt.contains(EXTRA_ARGS_MARKER)
            || params
                .negative_prompt
                .as_deref()
                .is_some_and(|texte| texte.contains(EXTRA_ARGS_MARKER))
        {
            return Err(StableDiffusionError::InvalidRequest(format!(
                "`{EXTRA_ARGS_MARKER}` est réservé au bloc construit par le client"
            )));
        }
        if let Some(n) = params.n
            && (n == 0 || n > self.max_n)
        {
            return Err(StableDiffusionError::InvalidRequest(format!(
                "n = {n} hors plafond 1..={}",
                self.max_n
            )));
        }
        if let Some((largeur, hauteur)) = params.size
            && (largeur == 0 || hauteur == 0 || largeur > self.max_side || hauteur > self.max_side)
        {
            return Err(StableDiffusionError::InvalidRequest(format!(
                "côté {largeur}x{hauteur} hors plafond 1..={} px",
                self.max_side
            )));
        }
        if let Some(steps) = params.steps
            && (steps == 0 || steps > self.max_steps)
        {
            return Err(StableDiffusionError::InvalidRequest(format!(
                "steps = {steps} hors plafond 1..={}",
                self.max_steps
            )));
        }
        if let Some(cfg) = params.cfg
            && !cfg.is_finite()
        {
            return Err(StableDiffusionError::InvalidRequest(format!(
                "cfg = {cfg} non fini"
            )));
        }
        Ok(())
    }
}

/// Prompt envoyé (`client.sdd`) : le prompt fourni, suivi d'un bloc
/// `<sd_cpp_extra_args>{..}</sd_cpp_extra_args>` sur une ligne portant les seuls réglages
/// fournis ; inchangé si aucun réglage n'est fourni.
fn sent_prompt(params: &ImageParams) -> Result<String, StableDiffusionError> {
    let mut extras = Map::new();
    if let Some(seed) = params.seed {
        extras.insert("seed".to_string(), Value::from(seed));
    }
    if let Some(negative) = params.negative_prompt.as_deref() {
        extras.insert("negative_prompt".to_string(), Value::from(negative));
    }
    let mut sample_params = Map::new();
    if let Some(steps) = params.steps {
        sample_params.insert("sample_steps".to_string(), Value::from(steps));
    }
    if let Some(cfg) = params.cfg {
        let mut guidance = Map::new();
        guidance.insert("txt_cfg".to_string(), Value::from(cfg));
        sample_params.insert("guidance".to_string(), Value::from(guidance));
    }
    if !sample_params.is_empty() {
        extras.insert("sample_params".to_string(), Value::from(sample_params));
    }
    if extras.is_empty() {
        return Ok(params.prompt.clone());
    }
    let bloc = serde_json::to_string(&extras).map_err(|err| {
        StableDiffusionError::InvalidRequest(format!("bloc d'arguments non sérialisable : {err}"))
    })?;
    Ok(format!(
        "{} <{EXTRA_ARGS_MARKER}>{bloc}</{EXTRA_ARGS_MARKER}>",
        params.prompt
    ))
}

/// Lit le début d'un corps d'erreur, en perte UTF-8, tronqué à `ERROR_BODY_MAX_CHARS`
/// caractères. Une lecture échouée remonte en `Err` : l'appelant la transforme en corps vide.
async fn read_error_body(mut response: reqwest::Response) -> Result<String, reqwest::Error> {
    let mut collected: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        collected.extend_from_slice(&chunk);
        if collected.len() >= ERROR_BODY_PROBE_BYTES {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&collected)
        .chars()
        .take(ERROR_BODY_MAX_CHARS)
        .collect())
}

/// Lit un corps de réponse au plus jusqu'à `max_bytes` octets ; au-delà, `InvalidResponse`
/// (`client.sdd`). Une lecture échouée remonte en `Transport`, URL retirée.
async fn read_body_capped(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, StableDiffusionError> {
    let mut collected: Vec<u8> = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| StableDiffusionError::Transport(err.without_url()))?
    {
        collected.extend_from_slice(&chunk);
        if collected.len() > max_bytes {
            return Err(StableDiffusionError::InvalidResponse(format!(
                "corps au-delà de {max_bytes} octets"
            )));
        }
    }
    Ok(collected)
}

#[cfg(test)]
mod tests {
    use super::ImageFormat;
    use super::ImageParams;
    use super::ImageResponse;
    use super::StableDiffusionClient;
    use super::StableDiffusionConfig;
    use super::StableDiffusionError;

    /// « mêmes règles de validation que `SystemOneClient::new` » (`client.sdd`) : schéma
    /// refusé, URL illisible et timeout nul sont des `Config`.
    #[test]
    fn configuration_invalide_refusee_a_la_construction() {
        let ftp = StableDiffusionConfig::new("ftp://x");
        assert!(matches!(
            StableDiffusionClient::new(ftp),
            Err(StableDiffusionError::Config(_))
        ));

        let bogus = StableDiffusionConfig::new("pas une url");
        assert!(matches!(
            StableDiffusionClient::new(bogus),
            Err(StableDiffusionError::Config(_))
        ));

        let mut zero = StableDiffusionConfig::new("https://sd.kydah.example");
        zero.timeout_secs = 0;
        assert!(matches!(
            StableDiffusionClient::new(zero),
            Err(StableDiffusionError::Config(_))
        ));
    }

    /// « Debug ne déverse ni prompt ni image » (`client.sdd`) : `prompt` et
    /// `negative_prompt` réduits à leur longueur en octets, `images` à leur nombre et leurs
    /// tailles ; ni les textes sentinelles ni les octets d'image n'apparaissent.
    #[test]
    fn debug_ne_deverse_ni_prompt_ni_image() {
        let mut params = ImageParams::new("SENTINELLE-prompt");
        params.negative_prompt = Some("NEGATIF-sentinel".to_string());
        let texte = format!("{params:?}");
        assert!(
            !texte.contains("SENTINELLE-prompt"),
            "le prompt a fuité dans le Debug : {texte}"
        );
        assert!(
            !texte.contains("NEGATIF-sentinel"),
            "le negative_prompt a fuité dans le Debug : {texte}"
        );
        assert!(
            texte.contains("17 octets"),
            "longueur du prompt absente : {texte}"
        );
        assert!(
            texte.contains("16 octets"),
            "longueur du negative_prompt absente : {texte}"
        );

        let reponse = ImageResponse {
            images: vec![vec![0xDE, 0xAD], vec![0xBE, 0xEF, 0x00]],
            output_format: ImageFormat::Png,
        };
        let texte = format!("{reponse:?}");
        for octet in ["222", "173", "190", "239"] {
            assert!(
                !texte.contains(octet),
                "un octet d'image a fuité dans le Debug : {texte}"
            );
        }
        assert!(texte.contains("2 images"), "nombre d'images absent : {texte}");
        assert!(
            texte.contains("2 octets") && texte.contains("3 octets"),
            "tailles des images absentes : {texte}"
        );
    }
}
