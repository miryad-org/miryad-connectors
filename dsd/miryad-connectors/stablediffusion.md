# Solution Design: Stable Diffusion

## Objective

Générer et retoucher des images par l'API compatible OpenAI (`/v1/images/generations`, `/v1/images/edits`), telle que la
sert `sd-server` de `stable-diffusion.cpp`, depuis Rust et depuis un script.

## Scope

Dans la Solution : la configuration, les plafonds de l'hôte, les deux appels, les erreurs, la face Rhai.

Hors Solution : le stockage des images, les routes natives `sdapi` et `sdcpp`, la vidéo, le choix du modèle chargé.

La génération ne modifie aucune donnée distante : `miryad-connectors#FR-6` (lecture seule) ne l'exclut pas.

## Requirements

- **FR-1 - MUST:** La face Rust offre `generate` et `edit` (images de référence, masque optionnel) et rend les octets des
  images.
    - **Source:** user instruction, 2026-12-30
    - **Realized by:** SpecDD /src/stablediffusion/client.sdd, /src/stablediffusion/error.sdd, /src/stablediffusion/mod.sdd
- **FR-2 - MUST:** Sous `rhai`, les mêmes opérations sont offertes à un script, les images étant des `Blob`. La crate ne
  lit ni n'écrit aucun fichier.
    - **Source:** user instruction, 2026-12-30
    - **Realized by:** SpecDD /src/stablediffusion/module.sdd
    - **Verified by:** `AC-1`
- **FR-3 - MUST:** L'hôte plafonne le nombre d'images, les dimensions demandées, les pas, les octets envoyés et reçus.
  Un dépassement est une erreur, jamais une réduction silencieuse.
    - **Source:** miryad-connectors#NFR-4
- **FR-4 - MUST:** `seed`, `steps`, `negative_prompt` et `cfg` sont des champs typés ; la crate construit le bloc
  `<sd_cpp_extra_args>` et refuse tout texte qui en porte un.
    - **Source:** user instruction, 2026-12-30
- **FR-5 - MUST NOT:** Ni l'URL ni la clé n'apparaissent dans un `Debug`, une trace ou une erreur, script compris.
    - **Source:** miryad-connectors#NFR-3
    - **Realized by:** SpecDD /src/redact.sdd

## Design Decisions

- **DEC-1 - Une feature `stablediffusion`, sans `vynil-core` en face Rust**
    - **Decision:** `reqwest` directement, comme `systemone`. Codes `MRD-SDIFFUSION-001` à `-005`.
    - **Source:** miryad-connectors#DEC-1, miryad-connectors#DEC-7
- **DEC-2 - Le prompt n'est jamais un canal de réglages**
    - **Context:** `sd-server` lit dans le prompt un bloc qui peut redéfinir `width`, `height` et `batch_count`, ce qui
      contournerait les plafonds de l'hôte.
    - **Decision:** Refus de `sd_cpp_extra_args` dans `prompt` et `negative_prompt`.
    - **Source:** `examples/server/routes_openai.cpp` de `stable-diffusion.cpp`, lu le 2026-12-30

## Acceptance Criteria

- **AC-1:** Un script génère une image puis la retouche.

## Open Issues

- **Masque sans effet avec FLUX.2 klein :** essai du 2026-12-31 contre `sd-server`, image identique sans masque, avec un
  masque à moitié blanc et avec un masque noir. `routes_openai.cpp` lit le champ `mask`, le programme de génération de ce
  modèle ne l'utilise pas. L'envoi du masque n'est donc validé contre aucun serveur.
- **`edit` sans `size` :** le serveur applique sa taille par défaut (`-W`/`-H`) s'il en a une, sinon celle de la première
  image (`routes_openai.cpp`) ; le plafond de dimensions de l'hôte ne s'applique alors pas.

## Essais

2026-12-31, `sd-server` avec FLUX.2 klein 4B : `generate`, `edit` (une et deux images), `n`, `size`, les trois formats,
`seed`, `steps`, `negative_prompt`, `cfg` et `model` acceptés ; réglages du bloc d'arguments retrouvés dans les
métadonnées des images. Non essayé : envoi d'une clé, passage par un proxy.
