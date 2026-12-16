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
  (`cannotCalculateChanges`, ou `invalidArguments` sur `sinceState`) produit un `reset` (`miryad-connectors#FR-15`),
  pas une erreur.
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

## Modèle neutre

Proposition issue de la confrontation ci-dessous, à ratifier avant la spec.

- **Identifiant :** opaque, qualifié par le compte. Le `Message-ID` est rendu à part comme clé de rapprochement, sans
  garantie d'unicité.
- **Boîtes :** un message appartient à **un ou plusieurs** conteneurs. Chaque boîte a un rôle facultatif (`inbox`,
  `sent`, `drafts`, `trash`, `junk`, `archive`, `all`).
- **Marques :** `seen`, `flagged`, `answered`, `draft`, plus des mots-clés libres.
- **Fil :** `thread_id` facultatif.
- **Critères de recherche communs :** `text`, `from`, `to`, `subject`, `since`, `before`, `unread`, `flagged`, boîte
  (par rôle ou identifiant). Les autres (`has_attachment`…) sont refusés par les comptes qui ne les gèrent pas.
- **Portée par défaut :** toutes les boîtes sauf `trash` et `junk`.
- **Correspondance textuelle :** celle du serveur. La façade ne promet ni sous-chaîne ni pertinence ; les résultats de
  plusieurs comptes sont triés par date.
- **Dates :** instants précis. Un connecteur dont le serveur filtre au jour (IMAP) affine lui-même.

## Confrontation à IMAP et Gmail (2026-12-16)

| Sujet | JMAP | IMAP | Gmail |
|---|---|---|---|
| Id stable | oui | seulement avec `OBJECTID` ; sinon dossier + `UIDVALIDITY` + `UID` | `X-GM-MSGID` |
| Conteneurs | plusieurs boîtes | un dossier | libellés, exposés comme dossiers |
| Fil | `threadId` | absent sans `OBJECTID` | `X-GM-THRID` |
| Modifications | `Email/changes` | `CONDSTORE` | `history.list` (API) |
| Suppressions | `Email/changes` | `QRESYNC`, sinon comparer les `UID` | `history.list` (API) |
| Historique perdu | refus du `state` | `UIDVALIDITY` changé | `404`, resynchronisation |
| Recherche | tous les comptes d'un coup | dossier par dossier, au jour près | `X-GM-RAW` ou `q` |

Observé sur Stalwart 1.0.1 (IMAP, 2026-12-16) :

- `CONDSTORE`, `QRESYNC`, `SPECIAL-USE`, `THREAD=REFERENCES` et `OBJECTID+` sont annoncés.
- Les identifiants se lisent par `FETCH … (OBJECTID)` ; la syntaxe `EMAILID` de la RFC 8474 est refusée. `EMAILID` et
  `THREADID` égalent les ids JMAP et survivent à la copie ; l'`UID` change à chaque déplacement.
- La recherche porte sur des mots ou des adresses entières, en IMAP comme en JMAP : `alice` ne trouve pas
  `alice@rennes.home`, `bonj` ne trouve pas `bonjour`.
- En JMAP, marquer ou déplacer un message le rend dans `updated`, sans dire ce qui a changé.

Gmail, d'après la documentation Google consultée le 2026-12-16 :

- L'IMAP reste offert, avec OAuth ([transition](https://knowledge.workspace.google.com/admin/sync/transition-from-less-secure-apps-to-oauth)) ;
  les mots de passe d'application y sont encore cités comme exception.
- Extensions : `X-GM-MSGID`, `X-GM-THRID`, `X-GM-LABELS`, `X-GM-RAW` ([page](https://developers.google.com/workspace/gmail/imap/imap-extensions)),
  qui ne dit rien de `CONDSTORE`/`QRESYNC` — `TBD`, à vérifier sur un compte réel.
- L'IMAP exige le scope complet `https://mail.google.com/` ; l'API offre `gmail.readonly`. Les deux sont « restreints »
  ([scopes](https://developers.google.com/workspace/gmail/api/auth/scopes)).
- Une application externe en mode « Testing » reçoit des jetons de rafraîchissement de **7 jours**
  ([OAuth](https://developers.google.com/identity/protocols/oauth2)). Un usage personnel ou limité (moins de 100
  utilisateurs) est dispensé de vérification ([aide](https://support.google.com/cloud/answer/13464323)).

## Testing

- Tests unitaires avec un faux serveur local.
- Validation de bout en bout sur une instance Stalwart de test déployée par le paquet `box`.
    - **Source:** user instruction, 2026-12-16

## Acceptance Criteria

- **AC-1:** Une CLI configure deux comptes d'une instance de test et liste les boîtes des deux.
- **AC-2:** Après l'arrivée d'un message, un second sondage avec le curseur rendu ne retourne que lui.

## Open Issues

- **Gmail, connecteur :** IMAP avec `XOAUTH2` et extensions `X-GM-*`, ou API Gmail. Recommandation : IMAP, qui sert aussi
  les autres serveurs ; l'API devient préférable si l'absence de `QRESYNC` se confirme ou si l'accès en lecture seule
  doit être garanti par le jeton.
- **Fournisseur de recherche (`miryad-connectors#FR-20`) :** forme du trait, fusion avec les résultats distants quand le
  cache est partiel, et fraîcheur annoncée — `TBD`, à fixer avec le modèle neutre.
- **Texte à indexer :** un message seulement HTML doit être converti en texte par quelqu'un (hôte ou crate) — `TBD`.
- **Authentification :** Basic (mot de passe applicatif) ou Bearer (OIDC) selon le compte — `TBD`.
