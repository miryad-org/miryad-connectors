# miryad-connectors

Clients standardisés pour l'écosystème miryad : face Rust async, face Rhai optionnelle, utilisables
depuis une CLI sans serveur web.

Disponible (non publié) :

- `systemone` — client de l'API System One.
- `feeds` — lecteur de flux RSS/Atom ([src/feeds/mod.sdd](src/feeds/mod.sdd)). Face Rust : `feed_read(url,
  since)` sans état, `feed_poll(url, cursor)` à curseur opaque versionné (fetch conditionnel `ETag`
  / `Last-Modified`, entrées nouvelles par guid), le client async `FeedClient` et les types
  normalisés `FeedEntry` / `FeedCursor` ; erreurs typées sans URL (`FEED-001`, `FEED-002`). Face
  Rhai (features `feeds` + `rhai`) : `feed_read` / `feed_poll` en script, ou le module qualifié
  `feeds::read` / `feeds::poll` ; `metadata` ajoute commentaires, noms de paramètres et types de
  retour aux inscriptions. Toute requête réelle exige `set_client_name` au préalable (ré-exporté à
  la racine de la crate), sinon `FeedError::Other` le nomme ; le double `feeds_mock`
  (`feeds_mock_module` / `feeds_mock_rhai_register`, fixtures avec `ETag` et `Last-Modified`) sert
  les mêmes noms de script sans réseau.
- `prometheus` — connecteur de lecture d'une API compatible Prometheus (Prometheus, Mimir, Thanos,
  VictoriaMetrics) ([src/observability/prometheus.sdd](src/observability/prometheus.sdd)), sur le noyau partagé `query_client` :
  face Rust `PrometheusClient::query` / `query_range` et la forme normalisée `SeriesResult` ; face
  Rhai (features `prometheus` + `rhai`) le module d'hôte `prometheus_module`, enregistré sous le nom
  de son choix, et le double `prometheus_mock` (fixtures, sans réseau). Erreurs typées `QueryError`,
  sans jeton ni URL. Toute requête réelle exige `set_client_name` au préalable (ré-exporté à la
  racine de la crate), sinon `QueryError::Other` le nomme.
- `loki` — connecteur de lecture de Loki ([src/observability/loki.sdd](src/observability/loki.sdd)), même noyau : face Rust
  `LokiClient::query_range` et la forme normalisée `LogsResult` (flux de lignes `[t, texte]`, `t` en
  ms UTC) ; face Rhai (features `loki` + `rhai`) le module d'hôte `loki_module` et le double
  `loki_mock` — un même script tourne sous les deux. Toute requête réelle exige `set_client_name`
  au préalable (ré-exporté à la racine de la crate), sinon `QueryError::Other` le nomme.

La feuille de route est dans [dsd/miryad-connectors.md](dsd/miryad-connectors.md).

Licence BSD-3-Clause.
