# Domain Definition: Miryad Connectors

## Purpose

Fournir à l'écosystème miryad des **clients standardisés** vers des services distants, sans obliger un consommateur à
embarquer la partie serveur web de `miryad-core`. Une CLI, une bibliothèque hôte (`lymaille`, `miryad-core`) ou un
script Rhai obtiennent le même client, avec le même contrat.

Le premier usage visé est un harnais LLM tenant le rôle d'une secrétaire personnelle : mail, agenda, contacts, tâches.

## Scope and Boundary

Dans le Domain : des clients sortants, sans état propre, configurés par leur hôte.

Hors Domain :

- tout ce qui sert des requêtes (routes, authentification des utilisateurs, MCP, OpenAPI) : `miryad-core` ;
- le client Matrix, qui dépend d'une base de données : il reste dans `miryad-core` ;
- le stockage, la planification et la déduplication définitive des données lues : l'appelant ;
- les clients Kubernetes, OCI, S3 et `diag`, qui restent dans `vynil-core` (`DEC-6`).

## Actors

- **Hôte** : le code Rust qui configure un client (endpoints, identifiants, plafonds) et le remet à son usage.
- **CLI** : un hôte sans serveur web ni moteur de script.
- **Script** : du Rhai, éventuellement écrit ou piloté par un LLM, qui n'agit qu'à travers ce que l'hôte lui remet.

## Terminology

- **Face Rust** : l'API async typée d'un client.
- **Face Rhai** : la projection synchrone des mêmes opérations dans un module Rhai.
- **Handle** : un client configuré par l'hôte, désigné par un nom ; le script n'en voit ni l'URL ni le secret.
- **Lecture** (`read`) : opération sans état. **Sondage** (`poll`) : lecture des nouveautés à partir d'un curseur.
- **Curseur** : valeur opaque et versionnée rendue par un sondage, persistée par l'appelant.

## Business Objectives

- **BO-1:** Un consommateur utilise un service distant de l'écosystème sans réécrire son client ni embarquer un serveur.
    - **Source:** user instruction, 2026-12-16
- **BO-2:** La logique d'assistant (tri du courrier, règles d'agenda, relances) s'écrit et évolue en scripts, avec une
  surface d'action bornée.
    - **Source:** ISSUE vynil-org/vynil-core#60
- **BO-3:** `vynil-core` ne porte plus les clients de services qui ne relèvent pas de son socle.
    - **Source:** user instruction, 2026-12-16

## Cross-Solution Requirements

- **FR-1 - MUST:** Chaque client est activable par sa propre feature Cargo, hors `default`.
    - **Source:** ISSUE vynil-org/vynil-core#60
    - **Verified by:** `AC-1`
- **FR-2 - MUST:** Chaque client a une face Rust async typée, utilisable sans moteur de script.
    - **Source:** user instruction, 2026-12-16
    - **Verified by:** `AC-2`
- **FR-3 - MUST:** Chaque client offre une face Rhai, activée par la feature `rhai`, avec les mêmes opérations. Elle peut
  être livrée après la face Rust.
    - **Source:** user instruction, 2026-12-16
- **FR-4 - MUST:** Endpoints et identifiants viennent de l'hôte ; un script ne peut ni les lire ni les changer. L'exception
  des flux publics est traitée par `miryad-connectors/feeds`.
    - **Source:** ISSUE vynil-org/vynil-core#60
- **FR-5 - MUST:** Un sondage rend un curseur opaque et versionné, que le client ne stocke pas. Un curseur perdu coûte une
  relecture, jamais une erreur.
    - **Source:** ISSUE vynil-org/vynil-core#60 ; contrat `feeds` de `vynil-core`
- **FR-6 - MUST:** La première version d'un client est en lecture seule. Les écritures sont un lot distinct, avec sa
  propre décision de contrat (confirmation humaine, droits par handle).
    - **Source:** ISSUE vynil-org/vynil-core#60
- **FR-7 - MUST:** Chaque client livre un double sans réseau, sous les mêmes noms de fonctions que le réel.
    - **Source:** ISSUE vynil-org/vynil-core#60

## Quality, Security and Constraints

- **NFR-1 - MUST:** La feature d'un client seule ne tire pas `rhai` dans le graphe de dépendances.
    - **Source:** user instruction, 2026-12-16 (« rhai doit rester optionnel »)
    - **Verified by:** `AC-2`
- **NFR-2 - MUST:** Le contenu distant (corps de mail, description d'événement, entrée de flux, ligne de log) est non
  fiable : son origine reste identifiable, il n'est ni rendu, ni interprété, et aucun lien n'est résolu.
    - **Source:** ISSUE vynil-org/vynil-core#60
- **NFR-3 - MUST NOT:** Aucun jeton, mot de passe ni URL à identifiants dans un message, un log ou un `Debug`.
    - **Source:** contrat `query_client` de `vynil-core`
- **NFR-4 - MUST:** Les lectures sont bornées (volume, durée) et ne tronquent jamais en silence.
    - **Source:** contrat `query_client` de `vynil-core`
- **CON-1:** La crate ne dépend ni de `miryad-core` ni de `lymaille`.
    - **Source:** BO-1
- **CON-2:** Un même binaire ne doit contenir qu'une version de `vynil-core` : sinon ses types Rhai se dédoublent et
  l'annulation peut ne plus se propager. `miryad-connectors` et ses consommateurs montent de version ensemble.
    - **Source:** ASSUMPTION: résolution Cargo des versions `0.x` incompatibles ; à prouver au premier lot concerné

## Domain Decisions

- **DEC-1 - S'appuyer sur `vynil-core`, avec `rhai` optionnel**
    - **Context:** `vynil-core` fournit le pont async/sync (`rt`), l'annulation et, pour Rhai, les types partagés.
    - **Decision:** Dépendance avec `default-features = false`. La face Rust n'active aucune feature qui implique `rhai`.
    - **Alternatives:** Crate autonome : duplication du pont et du client HTTP, divergence probable.
    - **Consequences:** `vynil_core::http::RestClient` n'est utilisable sans `rhai` qu'après vynil-org/vynil-core#78.
      Les clients neufs n'en dépendent pas.
    - **Source:** user instruction, 2026-12-16
- **DEC-2 - Une crate, une feature par client**
    - **Decision:** Pas de workspace multi-crates tant qu'aucun besoin ne l'impose.
    - **Source:** proposition du 2026-12-16, à ratifier à la relecture
- **DEC-3 - Le neuf avant les migrations**
    - **Decision:** Lot de rodage `systemone`, puis `jmap`, puis les autres clients neufs ; la migration de `feeds`,
      `prometheus` et `loki` vient ensuite.
    - **Consequences:** Les migrations profitent de vynil-org/vynil-core#78.
    - **Source:** user instruction, 2026-12-16
- **DEC-4 - API Rhai alignée, pas de trait commun prématuré**
    - **Decision:** JMAP, IMAP et DAV alignent leurs noms et leurs maps ; aucun trait public de type `MailSource` tant
      que deux implémentations n'existent pas.
    - **Source:** ISSUE vynil-org/vynil-core#60 (reco préliminaire)
- **DEC-5 - Migration fidèle, retrait après bascule**
    - **Decision:** Specs, code et tests sont repris tels quels, les évolutions viennent après. Le code d'origine est gelé
      et n'est retiré qu'une fois ses consommateurs basculés.
    - **Consequences:** Doublon temporaire assumé.
    - **Source:** user instruction, 2026-12-16
- **DEC-6 - `diag` et `S3Store` restent dans `vynil-core`**
    - **Source:** proposition du 2026-12-16, à ratifier à la relecture
- **DEC-7 - Codes d'erreur**
    - **Decision:** Des types d'erreur propres à la crate, un par client. Un client migré garde ses codes (`FEED-*`, `QUERY-*`,
      `MRD-SYSTEMONE-*`) ; un client neuf utilise `MRD-<DOMAINE>-NNN`.
    - **Source:** proposition du 2026-12-16, à ratifier à la relecture

## Solutions

| Solution | Responsabilité | Ordre |
|---|---|---|
| `miryad-connectors/systemone` | Client de décision System One, migré de `miryad-core` | 1 |
| `miryad-connectors/jmap` | Mail, puis contacts et agendas, par JMAP | 2 |
| `miryad-connectors/dav` | CalDAV (événements, tâches) et CardDAV | après `jmap` mail |
| `miryad-connectors/imap` | Mail par IMAP | à planifier |
| `miryad-connectors/feeds` | Flux RSS/Atom, migré de `vynil-core` | migrations |
| `miryad-connectors/observability` | Prometheus/Mimir et Loki, migrés de `vynil-core` | migrations |

## Acceptance Criteria

- **AC-1:** `cargo hack --each-feature clippy` passe.
- **AC-2:** Pour chaque client, `cargo tree --no-default-features --features <client> -e normal -i rhai` ne trouve rien.
- **AC-3:** Une CLI lit un service par la face Rust sans dépendre de `miryad-core`.

## Open Issues

- **Gmail :** les mails Gmail doivent passer par un connecteur spécialisé (user instruction, 2026-12-16). Sa forme est
  `TBD` ; voir `miryad-connectors/imap`.
- **Ordre après `jmap` mail :** contacts/agendas JMAP, DAV ou IMAP — `TBD`.
