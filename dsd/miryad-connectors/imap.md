# Solution Design: IMAP

## Objective

Lire le mail sur un serveur qui ne parle pas JMAP.

## Scope

Lecture et sondage. L'envoi (SMTP) et `IDLE` sont hors premier lot.

## Requirements

- **FR-1 - MUST:** Le sondage s'appuie sur `UIDVALIDITY` et `UID`, et sur `HIGHESTMODSEQ` quand CONDSTORE/QRESYNC est
  annoncé. Un changement d'`UIDVALIDITY` provoque une relecture.
    - **Source:** ISSUE vynil-org/vynil-core#60 (point 1) ; miryad-connectors#FR-5
- **FR-2 - MUST:** Le modèle de message est celui de `miryad-connectors/jmap`.
    - **Source:** miryad-connectors#DEC-4

## Open Issues

- **Gmail :** les sources consultées le 2026-12-16 annoncent la fin de Gmailify et du relevé POP d'autres comptes, mais
  **pas** la fin de l'accès IMAP aux boîtes Gmail (avec OAuth). Aucune annonce primaire de Google n'a été lue : `TBD`.
  Selon la réponse, le connecteur spécialisé demandé pour Gmail est IMAP avec `XOAUTH2`, ou un client de l'API Gmail.
  [Source secondaire](https://www.captaindns.com/en/blog/gmail-pop-checkmail-2026).
- **Priorité :** `TBD`, liée au point précédent.
- **Crate IMAP async :** à auditer.
