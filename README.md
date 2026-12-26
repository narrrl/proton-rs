# proton-rs

Shared building blocks for the Proton Drive app family built on
[proton-sdk-rs](https://github.com/narrrl/proton-sdk-rs):
[proton-drive-linux](https://github.com/narrrl/proton-drive-linux),
[Proton Gallery](https://github.com/narrrl/proton-gallery),
[Proton Stream](https://github.com/narrrl/proton-stream),
[Proton Read](https://github.com/narrrl/proton-read),
[Proton Sift](https://github.com/narrrl/proton-sift) and
[Tsukai](https://github.com/narrrl/tsukai).

proton-sdk-rs stays a pure port of Proton's API. Everything an *app* needs on
top of it — a local catalog, sync services, caches, shared UI tokens — lives
here, published to crates.io, so the apps depend on released versions instead
of git revisions of each other.

| Crate | What it holds |
|---|---|
| `proton-gallery-rs` | SDK-free photo library core: SQLite catalog, timeline/outline, albums, justified grid, places |
| `proton-gallery-drive-rs` | Proton Drive adapter for the gallery core (auth, Photos volume, Drive galleries) |
| `proton-gallery-app-rs` | Gallery application services: account, sync, media, video, albums, favorites, sharing, embedding in another app |
| `proton-auth-rs` | Credential storage: one `SecretStore` trait, chunking for small OS stores, and an OS keyring backend (feature `keyring`) that reconnects after a Secret Service restart and replaces items instead of editing them |
| `proton-base-rs` | Plumbing: versioned SQLite migrations with an application-id guard, crash-safe atomic file writes, JSON config helpers (feature `json`). Pins the suite's `rusqlite` |
| `proton-media-rs` | Media plumbing: block range maps, single-flight fetches, a crash-safe byte-budgeted disk block cache, seekable cached byte streams |
| `proton-drive-tree-rs` | Drive folder trees: one surface over public links and account folders, a parallel retrying cycle-safe walk, and the event feed read as "which crawled trees changed" |
| `proton-map-rs` | Offline vector basemap: PMTiles reader, vector tile decoder, anti-aliased raster tile renderer with light and dark styles and town labels, tile cache. `tools/basemap` builds the archive from Natural Earth and GeoNames |

```mermaid
graph TD
    APP["proton-gallery-app-rs"] --> GD["proton-gallery-drive-rs"]
    APP --> TREE["proton-drive-tree-rs"]
    GD --> TREE
    GD --> G["proton-gallery-rs"]
    GD --> AUTH["proton-auth-rs"]
    G --> BASE["proton-base-rs"]
    TREE --> SDK["proton-drive-rs, proton-sdk"]
    AUTH -.->|feature session| SDK
    MEDIA["proton-media-rs"] -.->|feature drive| SDK
    MAP["proton-map-rs"]
```

| App | Uses |
|---|---|
| proton-drive-linux | auth, base, media, map, gallery, gallery-drive, gallery-app |
| Proton Gallery | auth, media, map, gallery, gallery-drive, gallery-app |
| Proton Stream | auth, base, media, drive-tree |
| Proton Read | auth, base, media, drive-tree |
| Proton Sift, Tsukai | auth, base, drive-tree |

Depend on the crates you use. The umbrella crate `proton-rs`, which re-exported
the others behind features, is deprecated and gets no more versions.

## Versions

Each crate has its own version and follows semantic versioning; before 1.0 a
new minor version can break. `proton-auth-rs` (feature `session`),
`proton-media-rs` (feature `drive`), `proton-drive-tree-rs`,
`proton-gallery-drive-rs` and `proton-gallery-app-rs` have proton-sdk types in
their APIs, so a new minor version of the SDK means a new minor version of
each. [CHANGELOG.md](CHANGELOG.md) names the crates and versions of every
release. The minimum supported Rust version is 1.96.

## Local development across repos

App repos never commit a `[patch.crates-io]`. To build an app against a local
checkout of this workspace, put the override in the parent directory that holds
all checkouts (cargo reads config from parent directories):

```toml
# <checkouts>/.cargo/config.toml
[patch.crates-io]
proton-gallery-rs = { path = "proton-rs/crates/proton-gallery-rs" }
proton-gallery-drive-rs = { path = "proton-rs/crates/proton-gallery-drive-rs" }
proton-gallery-app-rs = { path = "proton-rs/crates/proton-gallery-app-rs" }
proton-auth-rs = { path = "proton-rs/crates/proton-auth-rs" }
proton-base-rs = { path = "proton-rs/crates/proton-base-rs" }
proton-media-rs = { path = "proton-rs/crates/proton-media-rs" }
proton-drive-tree-rs = { path = "proton-rs/crates/proton-drive-tree-rs" }
proton-map-rs = { path = "proton-rs/crates/proton-map-rs" }
```

## Shared release steps

The apps of the suite publish with the same steps, which live here. Each app pins a commit of them.

| Step | What it does |
|---|---|
| [`release-files`](.github/actions/release-files/action.yml) | Adds a list of the crates in the build (CycloneDX) and `SHA256SUMS` to the files of a release, and records on GitHub that the app's workflow built them |
| [`release-check`](.github/actions/release-check/action.yml) | Downloads the published release, verifies every file and installs the `.deb` in a clean Ubuntu |
| [`aur-publish.yml`](.github/workflows/aur-publish.yml) | Publishes the AUR packages |

## Performance

Proton round trips are slow; the apps feel fast because of the local catalog
and caches. Changes here must not regress the numbers in
[docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## License

MIT
