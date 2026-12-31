# Changelog

Format [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). API instable avant `1.0`.

## [Unreleased]

## [0.1.1] - 2026-12-31

### Sécurité

- `systemone` : le corps d'une réponse d'erreur distante n'apparaît plus dans le `Display` de
  `SystemOneError::Status` ; son `Debug`, écrit à la main, le rend `<redacted>` (`status` rendu),
  le champ `body` restant lisible par accès direct (audits 7a et 7c de `miryad-core`, reportés).
- `systemone` : le corps d'une réponse `2xx` est lu par morceaux et borné à 4 Mio (4 194 304
  octets) ; au-delà, `InvalidResponse("réponse trop volumineuse")` à message fixe, sans aucun
  octet du corps recopié (audit 5b de `miryad-core`, reporté).
- `systemone` : une réponse `2xx` illisible donne `InvalidResponse("réponse JSON invalide
  (ligne <l>, colonne <c>)")` à message fixe ; le message de serde, qui recopiait des valeurs du
  corps distant, n'est plus utilisé (reporté).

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
