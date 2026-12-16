# Solution Design: System One

## Objective

Migrer dans `miryad-connectors` le client de l'API System One (`POST /v1/systemone`) aujourd'hui dans `miryad-core`.
C'est le lot de rodage : petit, déjà spécifié et testé, sans dépendance à `vynil-core`, il éprouve le squelette du repo.

## Scope

Dans la Solution : la configuration, la requête, la réponse, les erreurs et leur caractère rejouable.

Hors Solution : le step de workflow `systemone`, qui reste dans `miryad-core` et consomme ce client.

## Requirements

- **FR-1 - MUST:** La feature `systemone` expose le contrat de `miryad-core` (`src/systemone/client.sdd`,
  `error.sdd`, `mod.sdd`), codes `MRD-SYSTEMONE-001` à `-004` compris.
    - **Source:** miryad-connectors#DEC-5
    - **Realized by:** SpecDD /src/systemone/client.sdd, /src/systemone/error.sdd, /src/systemone/mod.sdd (à créer)
    - **Verified by:** `AC-1`
- **FR-2 - MUST NOT:** La clé Bearer ne part jamais ailleurs que vers l'URL configurée : aucune redirection suivie.
    - **Source:** miryad-core `src/systemone/client.sdd`

## Compatibility and Migration

1. Porter les trois specs, le code et les tests.
2. Publier, puis faire consommer la crate par `miryad-core`.
3. Retirer le code d'origine de `miryad-core`.

## Acceptance Criteria

- **AC-1:** Les scénarios portés passent sous `--features systemone` et sous `--all-features`.

## Open Issues

- **Réexport :** `miryad-core` garde-t-il `miryad_core::systemone` en réexport ? Recommandation : oui, aucune rupture
  pour ses consommateurs.
- **Face Rhai (`miryad-connectors#FR-3`) :** elle n'existe pas aujourd'hui. Noms des fonctions et forme des maps `TBD` ;
  lot ultérieur.
