# Domain Definition: Miryad Connectors

## Purpose

Fournir à l'écosystème miryad des **clients standardisés** vers des services distants, sans obliger un consommateur à
embarquer la partie serveur web de `miryad-core`. Une CLI, une bibliothèque hôte (`lymaille`, `miryad-core`) ou un
script Rhai obtiennent le même client, avec le même contrat.

Le premier usage visé est `mesylf`, un hôte `miryad-core` personnel orienté assistance LLM : une app par axe, une vue du
jour et des apps de projet créées par l'utilisateur (DSD `mesylf`, dépôt voisin). Un harnais LLM en CLI reste un autre
consommateur.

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
- **`mesylf`** : un hôte qui tient un cache local et restreint ce que chaque app peut voir.
- **Script** : du Rhai, éventuellement écrit ou piloté par un LLM, qui n'agit qu'à travers ce que l'hôte lui remet.

## Terminology

- **Face Rust** : l'API async typée d'un client.
- **Face Rhai** : la projection synchrone des mêmes opérations dans un module Rhai.
- **Handle** : un client configuré par l'hôte, désigné par un nom ; le script n'en voit ni l'URL ni le secret.
- **Axe** : un des quatre domaines d'information personnelle — mail, contacts, agenda, tâches.
- **Compte** : une source nommée d'un axe, avec son connecteur. Le **compte principal** est celui par défaut de l'axe.
- **Façade** : l'API d'un axe, commune à tous ses comptes et indépendante de leur protocole.
- **Connecteur** : la réalisation d'un protocole (JMAP, IMAP, CalDAV, CardDAV) derrière une façade.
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

## Unified Access Requirements

Ils s'appliquent aux quatre axes (`miryad-connectors/mail`, `/contacts`, `/calendar`, `/tasks`).

- **FR-8 - MUST:** Pour chaque axe, l'hôte fournit la liste des comptes de l'utilisateur, quel que soit leur protocole,
  et désigne le compte principal de l'axe.
    - **Source:** user instruction, 2026-12-16
- **FR-9 - MUST:** Une lecture, une recherche ou un sondage sans compte désigné interroge tous les comptes de l'axe. Le
  compte principal sert aux opérations qui visent un seul endroit.
    - **Source:** user instruction, 2026-12-16
- **FR-10 - MUST:** Chaque résultat et chaque identifiant porte son compte. Aucun dédoublonnage entre comptes.
    - **Source:** proposition acceptée le 2026-12-16
- **FR-11 - MUST:** L'échec d'un compte ne fait pas échouer l'opération : les résultats des autres sont rendus, avec une
  erreur typée par compte en échec, jamais omise.
    - **Source:** proposition acceptée le 2026-12-16 ; miryad-connectors#NFR-4
- **FR-12 - MUST NOT:** Un critère qu'un connecteur ne sait pas appliquer n'est jamais ignoré en silence : il est refusé
  pour ce compte.
    - **Source:** proposition acceptée le 2026-12-16
- **FR-13 - MUST:** Le curseur d'un sondage multi-comptes porte un curseur par compte ; l'ajout ou le retrait d'un compte
  ne l'invalide pas.
    - **Source:** proposition acceptée le 2026-12-16 ; miryad-connectors#FR-5

## Synchronisation Requirements

L'hôte peut tenir un cache local, partiel, des données d'un axe (pour la recherche vectorielle entre autres). La crate ne
stocke rien ; elle donne de quoi tenir ce cache à jour.

- **FR-14 - MUST:** Un sondage rend les éléments **créés, modifiés et supprimés**, pas seulement les nouveautés, avec le
  curseur suivant et un indicateur qu'il reste des changements.
    - **Source:** user instruction, 2026-12-16 (cache local)
- **FR-15 - MUST:** Quand les changements ne peuvent plus être calculés pour un compte, le sondage le **signale**
  (`reset`) : l'hôte sait qu'il doit resynchroniser et purger ce qui n'est plus rendu. Jamais une relecture silencieuse.
    - **Source:** miryad-connectors#FR-14 ; miryad-connectors#NFR-4
- **FR-16 - MUST:** L'hôte peut énumérer un compte par pages bornées (amorçage, partiel ou total) et relire des éléments
  par lot d'identifiants.
    - **Source:** miryad-connectors#FR-14
- **FR-17 - MUST:** Les types neutres sont sérialisables (`serde`), pour être stockés par l'hôte.
    - **Source:** miryad-connectors#FR-14
- **FR-18 - MUST:** Chaque compte déclare la stabilité de ses identifiants : **stables** (l'élément garde son id en
  changeant de conteneur) ou **liés au conteneur** (un déplacement vaut suppression puis création).
    - **Source:** miryad-connectors#FR-14 ; `miryad-connectors/mail`, section Confrontation
- **FR-19 - MUST:** L'hôte fournit les secrets par une source appelée au besoin, pas seulement par une valeur fixe : les
  jetons OAuth expirent.
    - **Source:** ASSUMPTION: Gmail et les comptes OIDC imposent des jetons courts

- **FR-20 - MUST:** L'hôte peut brancher sur un axe un **fournisseur de recherche** adossé à son cache : la même
  recherche de la façade, en Rust comme en Rhai, offre alors la recherche sémantique. Sans fournisseur, la recherche reste
  distante et le critère sémantique est refusé (`miryad-connectors#FR-12`).
    - **Source:** user instruction, 2026-12-16

## Host Scoping Requirements

- **FR-21 - MUST:** L'hôte peut remettre à un script une façade **restreinte** (comptes choisis et filtre obligatoire)
  que le script ne peut pas élargir, lecture par identifiant comprise.
    - **Source:** proposition du 2026-12-16, à ratifier ; DSD `mesylf`, `mesylf/apps#FR-3`
- **FR-22 - MUST:** Un élément porte, quand sa source la fournit, une clé de corrélation indépendante de son identifiant
  (`Message-ID` pour le mail, `UID` iCalendar et vCard).
    - **Source:** proposition du 2026-12-16, à ratifier ; DSD `mesylf`, `mesylf/data#FR-2`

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
    - **Decision:** Lot de rodage `systemone`, puis les axes, `mail` en tête ; les migrations viennent ensuite. Exception :
      `feeds` passe devant tant que `mail` est en pause ; `prometheus` et `loki` gardent leur rang.
    - **Consequences:** `feeds` est le premier client à dépendre de `vynil-core` : il éprouve `DEC-1` et `CON-2`.
    - **Source:** user instruction, 2026-12-16 ; `feeds` avancé le 2026-12-30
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

- **DEC-8 - Quatre axes distincts, un comportement commun**
    - **Decision:** Chaque axe a sa feature, sa façade, ses comptes et son principal. Un même hébergement qui alimente
      plusieurs axes reste une commodité de configuration, pas un objet du modèle.
    - **Source:** user instruction, 2026-12-16
- **DEC-9 - La façade est la seule API publique d'un axe**
    - **Context:** Remplace `DEC-4` (API alignée sans trait commun), retirée.
    - **Decision:** Connecteurs et trait de connecteur sont internes. La façade est construite dès le premier lot, avec le
      seul connecteur JMAP.
    - **Consequences:** Un modèle neutre taillé sur un seul protocole est le risque : les types sont confrontés à IMAP
      (et aux libellés Gmail) avant la spec.
    - **Source:** user instruction, 2026-12-16
- **DEC-10 - Features d'axe et de connecteur**
    - **Decision:** `mail`, `contacts`, `calendar`, `tasks` portent les façades ; `<axe>-<protocole>` (ex. `mail-jmap`)
      ajoute un connecteur et implique son axe.
    - **Source:** proposition du 2026-12-16, à ratifier à la relecture

- **DEC-11 - La crate synchronise et délègue, elle ne stocke ni n'indexe**
    - **Context:** L'hôte tient un cache local partiel, avec recherche vectorielle.
    - **Decision:** La crate fournit les différences (`FR-14` à `FR-18`) et un point d'extension de recherche (`FR-20`).
      Stockage, embeddings et index sont à l'hôte. Le point d'extension est réservé dès le modèle du mail et livré après
      le premier lot.
    - **Alternatives:** Recherche entièrement chez l'hôte : un script aurait deux recherches différentes.
    - **Source:** user instruction, 2026-12-16

- **DEC-12 - Les écritures sont prévues dès le modèle**
    - **Context:** La lecture seule vient d'abord (`FR-6`), mais `mesylf` attend ensuite des écritures de l'utilisateur et
      du LLM, avec des droits différents.
    - **Decision:** Les types et façades sont conçus pour recevoir les écritures sans casser la lecture.
    - **Source:** proposition du 2026-12-16, à ratifier

## Solutions

| Solution | Responsabilité | Ordre |
|---|---|---|
| `miryad-connectors/systemone` | Client de décision System One, migré de `miryad-core` | 1 |
| `miryad-connectors/mail` | Façade mail ; connecteurs JMAP puis IMAP | 2 |
| `miryad-connectors/calendar` | Façade agenda ; JMAP ou CalDAV | après `mail` |
| `miryad-connectors/contacts` | Façade contacts ; JMAP ou CardDAV | après `mail` |
| `miryad-connectors/tasks` | Façade tâches ; CalDAV | après `mail` |
| `miryad-connectors/feeds` | Flux RSS/Atom, migré de `vynil-core` | en cours |
| `miryad-connectors/observability` | Prometheus/Mimir et Loki, migrés de `vynil-core` | migrations |

## Acceptance Criteria

- **AC-1:** `cargo hack --each-feature clippy` passe.
- **AC-2:** Pour chaque client, `cargo tree --no-default-features --features <client> -e normal -i rhai` ne trouve rien.
- **AC-3:** Une CLI lit un service par la face Rust sans dépendre de `miryad-core`.

## Open Issues

- **Gmail :** les mails Gmail doivent passer par un connecteur spécialisé (user instruction, 2026-12-16). Sa forme est
  `TBD` ; voir `miryad-connectors/mail`.
- **Ordre des lots :** `mesylf` propose une tranche fine (mail, agenda, tâches, un compte chacun) avant tout
  approfondissement du mail (DSD `mesylf`, `DEC-3`), ce qui modifierait `DEC-3` ici. `TBD`. Le lot mail est en pause
  avant spec.
- **`chrono` :** `cargo deny` le signale non maintenu (`RUSTSEC-2026-0543`). `vynil-core` en dépend, ses types Rhai de
  date compris ; les façades n'exposent pas de type `chrono`.
