# miryad-connectors

Clients standardisés pour l'écosystème miryad : face Rust async, face Rhai optionnelle, utilisables
depuis une CLI sans serveur web.

Disponible (non publié) :

- `systemone` — client de l'API System One.
- `feeds` — lecteur de flux RSS/Atom ([src/feeds.sdd](src/feeds.sdd)). Face Rust : `feed_read(url,
  since)` sans état, `feed_poll(url, cursor)` à curseur opaque versionné (fetch conditionnel `ETag`
  / `Last-Modified`, entrées nouvelles par guid), le client async `FeedClient` et les types
  normalisés `FeedEntry` / `FeedCursor` ; erreurs typées sans URL (`FEED-001`, `FEED-002`). Face
  Rhai (features `feeds` + `rhai`) : `feed_read` / `feed_poll` en script, ou le module qualifié
  `feeds::read` / `feeds::poll` ; `metadata` ajoute commentaires, noms de paramètres et types de
  retour aux inscriptions. Toute requête réelle exige `set_client_name` au préalable (ré-exporté à
  la racine de la crate), sinon `FeedError::Other` le nomme ; le double `feeds_mock`
  (`feeds_mock_module` / `feeds_mock_rhai_register`, fixtures avec `ETag` et `Last-Modified`) sert
  les mêmes noms de script sans réseau.

La feuille de route est dans [dsd/miryad-connectors.md](dsd/miryad-connectors.md).

Licence BSD-3-Clause.
