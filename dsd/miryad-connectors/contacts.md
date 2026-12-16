# Solution Design: Contacts

## Objective

Une façade contacts sur tous les comptes, par JMAP Contacts (RFC 9610) ou CardDAV (vCard).

## Requirements

Les exigences d'accès unifié (`miryad-connectors#FR-8` à `#FR-13`) s'appliquent.

## Constraints

- Sondage CardDAV : `sync-token` (RFC 6578), repli sur `ctag`/`etag`. Ni `PROPFIND` ni `REPORT` dans `RestClient`.
    - Source: ISSUE vynil-org/vynil-core#60 ; `vynil-core` `src/http.rs`, 0.11.0.

## Open Issues

- **Premier connecteur :** JMAP Contacts ou CardDAV — `TBD`.
- **Crates vCard/JSContact :** à auditer ; `io-jmap` garde les contacts en JSON brut, avec une conversion vCard optionnelle.
