# Solution Design: Flux RSS/Atom

## Objective

Migrer le lecteur de flux de `vynil-core` (`feed_read`, `feed_poll`, `FeedClient`, double) sans changer son
comportement.

## Scope

Le contrat de `vynil-core` `src/feeds.sdd`. Le module `feeds` de `miryad-core` (abonnements, stockage, garde réseau) est
une autre chose et reste où il est. L'app de flux de `mesylf` s'appuie sur ce module, pas sur cette Solution
(`mesylf/data#DEC-2`, proposition).

## Requirements

- **FR-1 - MUST:** Mêmes fonctions Rhai, même curseur `{ v: 1, ... }`, mêmes codes `FEED-001` et `FEED-002`.
    - **Source:** miryad-connectors#DEC-5
    - **Verified by:** `AC-1`

## Constraints

- La migration attend vynil-org/vynil-core#78 : `RestClient` implique `rhai` aujourd'hui (`miryad-connectors#NFR-1`).

## Compatibility and Migration

Consommateur à basculer : `lymaille` (feature `feeds`, relayée par `miryad-core` sous `lymaille-feeds`). Puis retrait de
`vynil-core` (`miryad-connectors#DEC-5`).

## Acceptance Criteria

- **AC-1:** Un curseur produit par `vynil-core` est accepté tel quel par la version migrée.

## Open Issues

- **Garde réseau (évolution après migration) :** un script peut passer n'importe quelle URL à `feed_read`, y compris une
  adresse interne ; la spec d'origine ne prévoit aucune garde, contrairement à `miryad-core`
  (`src/feeds/fetch.sdd`). Recommandation : garde activée par défaut, configurable par l'hôte, juste après le portage.
- **Convergence avec `miryad-core` :** son module `feeds` utilise `feed-rs` directement. Lui faire consommer l'analyse de
  cette Solution est `TBD`.
