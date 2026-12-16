# Solution Design: Mail

## Objective

Une façade mail unique sur tous les comptes de l'utilisateur. Premier connecteur : JMAP, vers Stalwart (`kydah/box`).

## Scope

Premier lot : comptes et principal, boîtes, recherche, lecture de messages, sondage des nouveautés, connecteur JMAP.

Hors premier lot : envoi et toute écriture (`miryad-connectors#FR-6`), push, connecteur IMAP.

## Requirements

Les exigences d'accès unifié (`miryad-connectors#FR-8` à `#FR-13`) s'appliquent.

- **FR-1 - MUST:** Lire un message rend en-têtes, corps texte et HTML bruts, et les pièces jointes **référencées**,
  jamais inlinées par défaut.
    - **Source:** ISSUE vynil-org/vynil-core#60 (point 2) ; miryad-connectors#NFR-2
- **FR-2 - MUST:** Le connecteur JMAP découvre la session (`/.well-known/jmap`, redirection comprise) et refuse avec une
  erreur typée un serveur sans la capacité mail.
    - **Source:** ISSUE vynil-org/vynil-core#60 ; RFC 8620
    - **Verified by:** `AC-1`
- **FR-3 - MUST:** Le sondage JMAP s'appuie sur `state` et `Email/changes`. Un curseur que le serveur refuse
  (`cannotCalculateChanges`, ou `invalidArguments` sur `sinceState`) provoque une relecture, pas une erreur.
    - **Source:** miryad-connectors#FR-5 ; RFC 8620 ; observation ci-dessous
    - **Verified by:** `AC-2`
- **FR-4 - MUST:** L'hôte peut fournir la CA de confiance d'un compte.
    - **Source:** ASSUMPTION: les instances auto-hébergées visées emploient souvent une CA privée (observé sur
      l'instance de test)

## Decisions

- **DEC-1 - Types d'`io-jmap`, transport à nous**
    - **Context:** Audit du 2026-12-16. `jmap-client` 0.4.5 : aucune CA personnalisée (seulement accepter tout
      certificat), `aws-lc-rs` imposé malgré la feature `ring` ([#34](https://github.com/stalwartlabs/jmap-client/issues/34)),
      un client HTTP neuf par requête, réponses lues sans borne, dépend de `chrono` (`RUSTSEC-2026-0543`), ni contacts
      ni agendas.
    - **Decision:** `io-jmap` épinglé, `default-features = false` (types seuls : `serde`, `serde_json`, `thiserror`,
      `url`), transport sur `reqwest` 0.12 (`rustls-tls`, fournisseur `ring`). Aucun type d'`io-jmap` dans l'API publique.
    - **Alternatives:** `jmap-client` ; types écrits par nous.
    - **Consequences:** Crate jeune (juin 2026) à un seul mainteneur, à API mouvante ; elle reste remplaçable.
    - **Source:** user instruction, 2026-12-16
    - **Observed in:** les types décodent la session, `Mailbox/get` et `Email/get` de l'instance de test.

## Current State

Observed in: Stalwart 1.0.1, paquet `box` `mail/stalwart` 0.1.9, sans SSO, le 2026-12-16.

- `/.well-known/jmap` répond `307` vers `/jmap/session`.
- L'authentification Basic est acceptée. Bearer n'a pas été essayé.
- Un envoi local entre deux comptes apparaît dans `Email/changes` du destinataire.
- Un `sinceState` invalide rend `invalidArguments`. L'analyse est permissive : `nimporte` est lu comme le state `n`.
- Le certificat peut être signé par une CA privée.

## IMAP (connecteur ultérieur, contraintes sur le modèle)

- Un message est dans un seul dossier en IMAP, dans plusieurs boîtes en JMAP (et sous plusieurs libellés chez Gmail).
- L'identifiant IMAP change au déplacement ; les fils de discussion n'y sont pas garantis.
- Le sondage s'appuie sur `UIDVALIDITY`/`UID`, et `HIGHESTMODSEQ` avec CONDSTORE/QRESYNC ; un changement
  d'`UIDVALIDITY` provoque une relecture (ISSUE vynil-org/vynil-core#60, point 1).

## Testing

- Tests unitaires avec un faux serveur local.
- Validation de bout en bout sur une instance Stalwart de test déployée par le paquet `box`.
    - **Source:** user instruction, 2026-12-16

## Acceptance Criteria

- **AC-1:** Une CLI configure deux comptes d'une instance de test et liste les boîtes des deux.
- **AC-2:** Après l'arrivée d'un message, un second sondage avec le curseur rendu ne retourne que lui.

## Open Issues

- **Modèle neutre :** types, noms des fonctions et critères de recherche communs `TBD`, confrontés à IMAP avant la spec.
- **Authentification :** Basic (mot de passe applicatif) ou Bearer (OIDC) selon le compte — `TBD`.
- **Gmail :** les sources consultées le 2026-12-16 annoncent la fin de Gmailify et du relevé POP d'autres comptes, pas
  celle de l'accès IMAP (avec OAuth). Aucune annonce primaire de Google lue : `TBD`. Selon la réponse, connecteur IMAP
  avec `XOAUTH2` ou API Gmail. [Source secondaire](https://www.captaindns.com/en/blog/gmail-pop-checkmail-2026).
