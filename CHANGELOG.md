# Changelog

Format [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). API instable avant `1.0`.

## [Unreleased]

## [0.2.0] - 2027-01-02

### Ajouté

- `feeds` : garde réseau et analyse assainies portées depuis `miryad-core` 0.15.0 — la politique
  réseau `FeedsNetPolicy` (plafonds, listes d'autorisation/interdiction, variables
  `MIRYAD_FEEDS_*`), le récupérateur `Fetcher` (jugement de chaque adresse résolue à chaque saut,
  redirections revérifiées, durée et taille bornées, une seule erreur générique `FeedUnavailable`
  pour que les échecs ne se distinguent pas) et l'erreur `FeedsError` aux codes stables
  `MRD-FEEDS-NNN`. La politique se pose par `set_feeds_net_policy` ou se lit de l'environnement du
  processus par `FeedsNetPolicy::from_env` ; sans pose, le défaut n'autorise que les adresses
  publiques.
- `feeds-sanitize` : analyse assainie des flux (`parse_feed`, `ParsedFeed`, `ParsedEntry`) — HTML
  neutralisé, bornes tenues, identités stables. Implique `feeds`.

### Changé

- `feeds` : `FeedsNetPolicy`, `IpNet`, `Fetcher`, `Resolver`, `SystemResolver`, `Validators`,
  `FetchOutcome`, `normalize_url`, `address_allowed` et `FeedsError` deviennent publics sous `miryad_connectors::feeds`.
- `feeds` : **rupture** — `feed_read`, `feed_poll` et `FeedClient` ne sortent plus que par le
  récupérateur gardé `Fetcher` : plus aucune requête par `vynil-core::http`. La politique est
  celle que l'hôte pose (`set_feeds_net_policy`), sinon les variables `MIRYAD_FEEDS_*`
  (`FeedsNetPolicy::from_env`), sinon le défaut : adresses publiques seules, bornes par défaut.
  Un script ne lit plus une adresse privée sans autorisation de l'hôte ; les redirections vers
  une adresse refusée sont refusées à leur tour. Le pont `rt::block_on` et le jeton
  d'annulation restent.
- `feeds` : **rupture** — `FeedError::Transport` et `FeedError::Status` sont retirées : tout
  échec du récupérateur (adresse refusée, résolution, redirection, statut, taille, délai,
  transport) rend `FeedError::Unavailable`, au message fixe `MRD-FEEDS-002: feed unavailable` —
  les échecs ne se distinguent plus, aucune URL, adresse ni statut n'est porté.
- `feeds` : **rupture** — une URL portant un nom d'utilisateur ou un mot de passe est refusée
  avant toute requête (`FEED-001`) ; les variables `HTTP_PROXY` et `HTTPS_PROXY` sont ignorées
  pour les flux : chaque saut part en direct vers les adresses jugées, sans mandataire.
- `feeds` : **rupture** — bornes par défaut de la garde réseau : corps plafonné à 2 Mio
  (2 097 152 octets), récupération bornée à 10 secondes, 3 redirections suivies au plus.

### Retiré

- `feeds` : **rupture** — `FeedClient::with_rest_client` disparaît (le client hôte est retiré :
  chaque requête part sous la politique du module) ; `FeedClient::new()` et `Default` restent.

## [0.1.1] - 2027-01-01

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
