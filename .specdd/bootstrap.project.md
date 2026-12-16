# SpecDD project specific overrides

## Flux : DSD, puis SpecDD test-first

1. **Domain / Solution** (`dsd/`) — le pourquoi, les exigences, les décisions. Une évolution entre par là.
2. **Spec** — rédigée avec l'agent `spec-dd` (ou `spec-reverse` pour un portage), approuvée par le développeur principal.
3. **Test d'abord** — chaque `Scenario` devient un test qui échoue pour la bonne raison.
4. **Implémentation minimale** — dans le périmètre `Owns` / `Can modify`.
5. **Validation** — `validator` : spec ↔ code ↔ tests et batterie de `tooling.sdd`.
6. **Clôture** — `[x]` seulement après synthèse verte ; un commit par case cochée.

Questions rencontrées pendant un cycle : écrites sous la case, dans les `Tasks` de la spec. `[?]` : sans effet sur le
contrat (choix provisoire noté). `[!]` : change un `Must`, un `Scenario`, un code d'erreur, la sécurité ou
l'architecture — le point n'est pas implémenté. Pendant un cycle, ni `Must`, ni `Scenario`, ni `dsd/` ne sont modifiés.

## Une spec par fichier source

- `src/foo.rs` ↔ `src/foo.sdd`, décrivant tout le comportement observable.
- Un client et son double (`foo.rs` + `foo_mock.rs`) partagent une spec : un seul contrat.
- Un fichier de `tests/` a un seul propriétaire, la spec du contrat qu'il exerce.

## Portage d'un client existant

La spec d'origine, le code et les tests sont repris tels quels ; seuls changent les chemins, le type d'erreur et ce
que la Solution nomme. Une évolution est une tâche distincte, après le portage (DSD `miryad-connectors` `DEC-5`).

## Contrats transverses (toute spec de `src/`)

- La feature sous laquelle le fichier compile est dite ; la face Rust ne dépend jamais de `rhai`.
- Erreurs typées à code stable, jamais de panique.
- Identifiants et endpoints fournis par l'hôte ; jamais visibles d'un script, d'un log ou d'un `Debug`.
- Tout contenu distant est non fiable : ni rendu, ni interprété, ni suivi.
- Tests sans réseau externe.

## Correction de bug

Le contrat d'abord : si la spec est fausse, la corriger (approbation requise) ; puis le test, puis le correctif.
