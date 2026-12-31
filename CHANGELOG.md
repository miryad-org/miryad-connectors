# Changelog

Format [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). API instable avant `1.0`.

## [Unreleased]

## [0.1.0] - 2026-12-31

### Ajouté

- `systemone` : client de l'API System One, porté depuis `miryad-core`. Sa face Rhai (features
  `systemone` + `rhai`) : le module d'hôte `systemone_module(client, modèle)` expose `ask(state,
  questions)` et les constructeurs `noul`, `choice` et `score`, réponses par identifiant de question.
- `stablediffusion` : client d'images compatibles OpenAI, face Rust `generate` / `edit` avec les
  plafonds de l'hôte, et face Rhai (features `stablediffusion` + `rhai`) `stablediffusion_module`
  (images en `Blob`).
- `feeds` : lecteur de flux RSS/Atom, porté depuis `vynil-core` 0.11.0.
- `prometheus` et `loki` : connecteurs en lecture et leur noyau `query_client`, portés depuis `vynil-core` 0.11.0.
- Features `rhai` et `metadata` ; `rhai` reste absent du graphe sans elles.
