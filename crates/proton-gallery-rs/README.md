# proton-gallery-rs

The core of a photo library, without a user interface and without a Proton SDK:
it knows media sources only through the `MediaSource` trait.

- **Catalog**: a SQLite database of sources, assets and albums, with
  append-only migrations. Scans commit page by page and resume where they
  stopped.
- **Library**: timeline outline and pages, filters, albums, tags, favorites,
  hidden albums.
- **Grid**: a justified layout that is computed from shapes alone.
- **Places**: photo locations, and clustering for a map.
- **Local media**: imported files, phone folders and backup state, and Google
  Takeout exports read without extracting them.

[`proton-gallery-drive-rs`](https://crates.io/crates/proton-gallery-drive-rs)
provides the Proton Drive and Photos sources, and
[`proton-gallery-app-rs`](https://crates.io/crates/proton-gallery-app-rs) the
services an app is built from.

Part of [proton-rs](https://github.com/narrrl/proton-rs). MIT licensed.
