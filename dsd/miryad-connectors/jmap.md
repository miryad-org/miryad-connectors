# Solution Design: JMAP

## Objective

Lire par JMAP le mail, puis les contacts et les agendas. La première cible est Stalwart, empaqueté dans `kydah/box`.

## Scope

Lot 1 : session, boîtes, recherche et lecture de messages, sondage des nouveautés. Lots suivants : contacts, agendas.

Hors lot 1 : envoi et toute écriture (`miryad-connectors#FR-6`), push (EventSource, WebSocket).

## Current State

- Stalwart annonce `core`, `mail`, `submission`, `contacts` (RFC 9610), `calendars` (draft-ietf-jmap-calendars) et
  `filenode`, entre autres. **JMAP Tasks n'est pas annoncé.** Source : [capacités JMAP de Stalwart][caps], consulté le
  2026-12-16.
- La crate [`jmap-client`][client] 0.4.5 (Apache-2.0 OR MIT, async par défaut, `reqwest` 0.13) documente Core, Mail,
  WebSocket et Sieve ; elle ne documente ni les contacts ni les agendas. Source : son README, consulté le 2026-12-16.
- Observed in: paquet `box` `mail/stalwart`, `app_version` 1.0.1.

## Requirements

- **FR-1 - MUST:** Découvrir la session (`/.well-known/jmap`, RFC 8620) et refuser avec une erreur typée un serveur qui
  n'annonce pas la capacité demandée.
    - **Source:** ISSUE vynil-org/vynil-core#60 ; RFC 8620
    - **Verified by:** `AC-1`
- **FR-2 - MUST:** Lire un message rend en-têtes, corps texte et HTML bruts, et les pièces jointes **référencées**, jamais
  inlinées par défaut.
    - **Source:** ISSUE vynil-org/vynil-core#60 (point 2) ; miryad-connectors#NFR-2
- **FR-3 - MUST:** Le sondage s'appuie sur `state` et `*/changes` (RFC 8620). Un serveur qui ne peut plus calculer les
  changements (`cannotCalculateChanges`) provoque une relecture, pas une erreur.
    - **Source:** miryad-connectors#FR-5 ; RFC 8620
    - **Verified by:** `AC-2`

## Testing

- Les tests unitaires utilisent un faux serveur local.
- La validation de bout en bout vise une instance Stalwart de test déployée par le paquet `box`.
    - **Source:** user instruction, 2026-12-16

## Acceptance Criteria

- **AC-1:** Une CLI ouvre une session sur une instance Stalwart de test et liste les boîtes.
- **AC-2:** Après l'arrivée d'un message, un second sondage avec le curseur rendu ne retourne que lui.

## Open Issues

- **Crate :** `jmap-client`, ou couche typée propre sur `reqwest`. Recommandation : l'auditer (maintenance, graphe,
  `rustsec`, TLS `ring` sans `aws-lc-rs`) et l'adopter pour le mail si l'audit passe ; contacts et agendas restent à
  évaluer. À trancher avant la spec.
- **Authentification :** Basic (mot de passe applicatif) ou Bearer (OIDC) — `TBD` selon ce que l'instance cible accepte.
- **Tâches :** sans JMAP Tasks côté Stalwart, elles passent par CalDAV `VTODO` (`miryad-connectors/dav`).
- **Modèle de données Rhai :** noms des fonctions et des champs `TBD` ; ils serviront de référence à `imap`.

## References

- [capacités JMAP de Stalwart][caps]
- [jmap-client][client]

[caps]: https://stalw.art/docs/email/jmap/capabilities/
[client]: https://github.com/stalwartlabs/jmap-client
