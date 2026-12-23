# proton-rs

**Deprecated.** This crate only re-exported the `proton-*-rs` crates behind
features. Depend on the crates you use directly: they are released on their
own, and this one gets no more versions.

| Feature | Crate |
|---|---|
| `auth`, `auth-session`, `auth-keyring` | [`proton-auth-rs`](https://crates.io/crates/proton-auth-rs) |
| `base`, `base-json` | [`proton-base-rs`](https://crates.io/crates/proton-base-rs) |
| `media`, `media-image`, `media-drive` | [`proton-media-rs`](https://crates.io/crates/proton-media-rs) |
| `drive-tree` | [`proton-drive-tree-rs`](https://crates.io/crates/proton-drive-tree-rs) |
| `gallery` | [`proton-gallery-rs`](https://crates.io/crates/proton-gallery-rs) |
| `gallery-drive` | [`proton-gallery-drive-rs`](https://crates.io/crates/proton-gallery-drive-rs) |
| `gallery-app` | [`proton-gallery-app-rs`](https://crates.io/crates/proton-gallery-app-rs) |

## Moving away

Replace the dependency with the crates behind the features you enabled, and
`proton_rs::media::..` with `proton_media_rs::..`. The types are the same ones.

Part of the [proton-rs workspace](https://github.com/narrrl/proton-rs), which is
maintained. Only this umbrella crate is deprecated. MIT licensed.
