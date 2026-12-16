# Solution Design: CalDAV et CardDAV

## Objective

Lire les agendas (`VEVENT`), les tâches (`VTODO`) et les contacts (vCard) sur un serveur DAV.

## Scope

Un noyau commun iCalendar/vCard et découverte DAV, puis CalDAV et CardDAV. Écritures hors premier lot.

## Requirements

- **FR-1 - MUST:** Le sondage utilise `sync-token` (RFC 6578), avec repli sur `ctag`/`etag`.
    - **Source:** ISSUE vynil-org/vynil-core#60 (point 1) ; miryad-connectors#FR-5
    - **Verified by:** `AC-1`
- **FR-2 - MUST:** Récurrences (`RRULE`, `EXDATE`, instances surchargées) et fuseaux sont rendus sans perte.
    - **Source:** ISSUE vynil-org/vynil-core#60 (point 2)

## Constraints

- `vynil_core::http::RestClient` n'expose ni `PROPFIND` ni `REPORT` : la Solution utilise `reqwest` directement.
    - Observed in: `vynil-core` `src/http.rs`, 0.11.0.

## Acceptance Criteria

- **AC-1:** Après modification d'un événement sur une instance Stalwart de test, un sondage le retourne seul.

## Open Issues

- **Crates iCalendar/vCard/DAV :** à auditer avant la spec.
- **Récurrences :** le client les expanse-t-il sur une fenêtre, ou rend-il la règle brute ? `TBD`.
- **Priorité :** les tâches n'existent que par cette voie avec Stalwart (`miryad-connectors/jmap`), ce qui peut avancer ce
  lot devant les contacts et agendas JMAP.
