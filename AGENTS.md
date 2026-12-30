# AGENTS.md — miryad-connectors

Before working on this project, read `.specdd/bootstrap.md`, then `.specdd/bootstrap.project.md`.

Assume the role, rules, workflow and implementation constraints described in SpecDD. Treat the
SpecDD specs as source-adjacent development contracts, not optional documentation.

## Projet

Crate Rust de **clients standardisés** pour l'écosystème miryad : une face Rust async typée et une face
Rhai optionnelle par client, utilisables depuis une CLI sans la partie serveur web de `miryad-core`.
BSD-3-Clause, API instable avant `1.0`.

Le contexte durable n'est pas à re-déduire du code :

- `dsd/miryad-connectors.md` — le Domain : périmètre, contrats communs, ordre des lots
- `dsd/miryad-connectors/*.md` — une Solution par famille de clients
- `miryad-connectors.sdd` — spec racine ; `src/**/*.sdd` — le contrat d'un fichier source
- `tooling.sdd` — harnais clippy/rustfmt et batterie ; `.github/workflows/workflows.sdd` — CI
- `.specdd/plugins/**/dsd/plugin.md` — règles DSD (à lire avant d'éditer `dsd/`)

## Flux de travail

`Domain → Solution → spec approuvée → tests depuis les Scenario (rouges) → implémentation minimale → validation → [x]`

Aucun fichier de `src/` sans spec approuvée par le développeur principal. Détail dans
`.specdd/bootstrap.project.md`.

## Agents (`.opencode/agents/`)

| Agent | Mode | Rôle |
|---|---|---|
| `spec-dd` | primary | Rédige les specs avec le développeur principal et orchestre les sous-agents. Ne code jamais. |
| `spec-reverse` | subagent | Décrit un fichier existant (portage) sans toucher le code. |
| `implementer` | subagent | Réalise une spec : tests d'abord, puis implémentation minimale. |
| `implementer-primary` | primary | `implementer` lançable par `opencode run --agent` ; ne commite pas, ne touche pas aux `.sdd`. |
| `validator` | subagent | Lecture seule : spec ↔ code ↔ tests et batterie. |

## Batterie

La liste contractuelle est dans `tooling.sdd`.

```bash
cargo test
cargo test --no-default-features
cargo test --all-features
cargo test --no-default-features --features feeds
cargo test --no-default-features --features feeds,rhai
cargo test --no-default-features --features prometheus
cargo test --no-default-features --features prometheus,rhai
cargo test --no-default-features --features loki
cargo test --no-default-features --features loki,rhai
cargo test --no-default-features --features systemone
cargo test --no-default-features --features systemone,rhai
cargo test --no-default-features --features stablediffusion
cargo test --no-default-features --features stablediffusion,rhai
cargo clippy --all-targets -- -D warnings
cargo clippy --no-default-features --all-targets -- -D warnings
cargo clippy --all-features --all-targets -- -D warnings
cargo hack --each-feature clippy -- -D warnings
cargo fmt --check
npx specdd lint
```

## Conventions

- `tracing` pour toute trace ; jamais `println!` / `eprintln!` / `dbg!`.
- Jamais de jeton, de mot de passe ni d'URL à identifiants dans un message, un log ou un `Debug`.
- Pas de `Co-Authored-By` dans les messages de commit ; `git push` uniquement sur demande explicite.
