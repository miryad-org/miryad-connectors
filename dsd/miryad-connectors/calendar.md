# Solution Design: Agenda

## Objective

Une façade agenda sur tous les comptes, par JMAP Calendars ou CalDAV (`VEVENT`).

## Requirements

Les exigences d'accès unifié (`miryad-connectors#FR-8` à `#FR-13`) s'appliquent.

- **FR-1 - MUST:** Récurrences (`RRULE`, `EXDATE`, instances surchargées) et fuseaux sont rendus sans perte.
    - **Source:** ISSUE vynil-org/vynil-core#60 (point 2)
- **FR-2 - MUST:** Le sondage CalDAV utilise `sync-token` (RFC 6578), avec repli sur `ctag`/`etag`.
    - **Source:** ISSUE vynil-org/vynil-core#60 (point 1) ; miryad-connectors#FR-5

## Constraints

- `vynil_core::http::RestClient` n'expose ni `PROPFIND` ni `REPORT` : CalDAV utilise `reqwest` directement.
    - Observed in: `vynil-core` `src/http.rs`, 0.11.0.

## Open Issues

- **Premier connecteur :** Stalwart offre JMAP Calendars (encore en brouillon IETF) et CalDAV — `TBD`.
- **Récurrences :** expansion sur une fenêtre ou règle brute — `TBD`.
- **Crates iCalendar/DAV :** à auditer avant la spec.
