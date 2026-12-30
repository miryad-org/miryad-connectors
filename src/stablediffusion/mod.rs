//! Client des routes d'images compatibles OpenAI, telles que les sert `sd-server`
//! (`dsd/miryad-connectors/stablediffusion`), derrière la feature `stablediffusion`. Le client
//! HTTP (`client.rs`), sa taxonomie d'erreur (`error.rs`) et, sous `rhai`, la face script
//! (`module.rs`, contrat groupé dans ./module.sdd).

/// Client HTTP `/v1/images/generations` et `/v1/images/edits` : configuration, paramètres,
/// réponse et client.
pub mod client;
/// Taxonomie d'erreur `MRD-SDIFFUSION-NNN`.
pub mod error;
/// Face Rhai de l'hôte (`module.sdd`) : `stablediffusion_module`, images en `Blob`.
#[cfg(feature = "rhai")]
mod module;

pub use client::{ImageFormat, ImageParams, ImageResponse, StableDiffusionClient, StableDiffusionConfig};
pub use error::StableDiffusionError;

/// Module d'hôte Rhai sur [`StableDiffusionClient`] (`module.sdd`, `stablediffusion` + `rhai`
/// seulement) : `generate` et `edit`, images en `Blob`.
#[cfg(feature = "rhai")]
#[cfg_attr(docsrs, doc(cfg(all(feature = "stablediffusion", feature = "rhai"))))]
pub use module::stablediffusion_module;
