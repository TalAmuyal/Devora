# Config (`devora-config`)

- Every config write goes through `ConfigDoc::edit`, and a new writer supplies only its change (and its own validation), never its own read-and-replace, because a write outside the guard can lose a sibling key another writer changed in between.
