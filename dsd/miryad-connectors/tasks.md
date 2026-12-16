# Solution Design: Tâches

## Objective

Une façade tâches sur tous les comptes, par CalDAV (`VTODO`).

## Requirements

Les exigences d'accès unifié (`miryad-connectors#FR-8` à `#FR-13`) s'appliquent.

## Constraints

- Stalwart n'annonce pas JMAP Tasks (constaté le 2026-12-16) : CalDAV est la seule voie avec lui.

## Open Issues

- **Noyau DAV/iCalendar :** commun avec `miryad-connectors/calendar` ; il se construit avec le premier des deux axes.
- **Priorité :** `TBD`.
