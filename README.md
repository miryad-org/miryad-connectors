# miryad-connectors

Clients standardisés pour l'écosystème miryad : face Rust async, face Rhai optionnelle, utilisables
depuis une CLI sans serveur web.

Disponible (non publié) :

- `systemone` — client de l'API System One ([src/systemone/mod.sdd](src/systemone/mod.sdd)). Face Rust
  : `SystemOneClient::ask` avec `SystemOneRequest` / `SystemOneResponse`, erreurs typées sans secret
  (`MRD-SYSTEMONE-NNN`). Face Rhai (features `systemone` + `rhai`) : le module d'hôte
  `systemone_module(client, modèle)`, enregistré sous le nom de son choix ; le script appelle
  `ask(state, questions)` avec les constructeurs de questions typées `noul`, `choice` et `score`, et lit
  les réponses par identifiant de question. L'endpoint, la clé et le modèle sont fixés par l'hôte seul.
- `stablediffusion` — client d'images compatibles OpenAI
  ([src/stablediffusion/mod.sdd](src/stablediffusion/mod.sdd)). Face Rust : `StableDiffusionClient::generate`
  / `edit`, plafonds de l'hôte (`max_n`, `max_side`, `max_steps`, octets) appliqués avant envoi ; face
  Rhai (features `stablediffusion` + `rhai`) : le module d'hôte `stablediffusion_module(client)`,
  `generate` / `edit` chacun en deux arités, images en `Blob`, plafonds de l'hôte appliqués.
- `feeds` — lecteur de flux RSS/Atom ([src/feeds/mod.sdd](src/feeds/mod.sdd)). Face Rust : `feed_read(url,
  since)` sans état, `feed_poll(url, cursor)` à curseur opaque versionné (fetch conditionnel `ETag`
  / `Last-Modified`, entrées nouvelles par guid), le client async `FeedClient` et les types
  normalisés `FeedEntry` / `FeedCursor` ; erreurs typées sans URL (`FEED-001`, `FEED-002`). Face
  Rhai (features `feeds` + `rhai`) : `feed_read` / `feed_poll` en script, ou le module qualifié
  `feeds::read` / `feeds::poll` ; `metadata` ajoute commentaires, noms de paramètres et types de
  retour aux inscriptions. Toute requête réelle exige `set_client_name` au préalable (ré-exporté à
  la racine de la crate), sinon `FeedError::Other` le nomme.
- `prometheus` — connecteur de lecture d'une API compatible Prometheus (Prometheus, Mimir, Thanos,
  VictoriaMetrics) ([src/observability/prometheus.sdd](src/observability/prometheus.sdd)), sur le noyau partagé `query_client` :
  face Rust `PrometheusClient::query` / `query_range` et la forme normalisée `SeriesResult` ; face
  Rhai (features `prometheus` + `rhai`) le module d'hôte `prometheus_module`, enregistré sous le nom
  de son choix. Erreurs typées `QueryError`, sans jeton ni URL. Toute requête réelle exige
  `set_client_name` au préalable (ré-exporté à la racine de la crate), sinon `QueryError::Other` le nomme.
- `loki` — connecteur de lecture de Loki ([src/observability/loki.sdd](src/observability/loki.sdd)), même noyau : face Rust
  `LokiClient::query_range` et la forme normalisée `LogsResult` (flux de lignes `[t, texte]`, `t` en
  ms UTC) ; face Rhai (features `loki` + `rhai`) le module d'hôte `loki_module`. Toute requête réelle
  exige `set_client_name` au préalable (ré-exporté à la racine de la crate), sinon `QueryError::Other` le nomme.

La feuille de route est dans [dsd/miryad-connectors.md](dsd/miryad-connectors.md).

Licence BSD-3-Clause.
