# Solution Design: Prometheus/Mimir et Loki

## Objective

Migrer les deux connecteurs de lecture de `vynil-core` et leur noyau commun `query_client`.

## Scope

Le contrat de `vynil-core` `src/query_client.sdd`, `prometheus.sdd` et `loki.sdd` : clients configurés par l'hôte,
lectures bornées. Les doubles de l'origine ne sont pas repris : ces connecteurs n'entrent pas dans les chaînes de test
de `vynil` (user instruction, 2026-12-30).

## Requirements

- **FR-1 - MUST:** Features `prometheus` et `loki` indépendantes, noyau commun `query_client` (types publics), mêmes modules Rhai, mêmes codes
  `QUERY-001` à `QUERY-009`.
    - **Source:** miryad-connectors#DEC-5
    - **Verified by:** `AC-1`

## Constraints

- vynil-org/vynil-core#78, livrée en `vynil-core` 0.11.0, ne bloque plus la migration (`miryad-connectors#NFR-1`).
- Réalisée par SpecDD /src/observability/query_client.sdd, /src/observability/prometheus.sdd,
  /src/observability/loki.sdd.

## Compatibility and Migration

Consommateurs à basculer avant retrait : `lymaille` (features `prometheus`, `loki`) et `miryad-core` (relais des features
et usage de `QueryClient`). Les chemins `vynil_core::query_client::*` changent : rupture d'API Rust assumée.

## Acceptance Criteria

- **AC-1:** Les scénarios portés passent, et les scripts existants s'exécutent sans modification.

## Open Issues

- **Panique amont hors runtime :** corrigée ici ; toujours présente dans `vynil-core`. Suivi : https://github.com/vynil-org/vynil-core/issues/94.
- **Logs amont :** l'URL, query et identifiants compris, sort en `debug` depuis `vynil-core`
  (https://github.com/vynil-org/vynil-core/issues/93).
