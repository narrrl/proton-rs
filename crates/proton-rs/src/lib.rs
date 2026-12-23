//! **Deprecated.** This crate only re-exported the `proton-*-rs` crates behind
//! features. Depend on the crates you use directly: they are released on their
//! own, and this one gets no more versions.
//!
//! | Feature | Crate |
//! |---|---|
//! | `auth`, `auth-session`, `auth-keyring` | [`proton-auth-rs`](https://crates.io/crates/proton-auth-rs) |
//! | `base`, `base-json` | [`proton-base-rs`](https://crates.io/crates/proton-base-rs) |
//! | `media`, `media-image`, `media-drive` | [`proton-media-rs`](https://crates.io/crates/proton-media-rs) |
//! | `drive-tree` | [`proton-drive-tree-rs`](https://crates.io/crates/proton-drive-tree-rs) |
//! | `gallery` | [`proton-gallery-rs`](https://crates.io/crates/proton-gallery-rs) |
//! | `gallery-drive` | [`proton-gallery-drive-rs`](https://crates.io/crates/proton-gallery-drive-rs) |
//! | `gallery-app` | [`proton-gallery-app-rs`](https://crates.io/crates/proton-gallery-app-rs) |

#[cfg(feature = "auth")]
pub use proton_auth_rs as auth;
#[cfg(feature = "base")]
pub use proton_base_rs as base;
#[cfg(feature = "drive-tree")]
pub use proton_drive_tree_rs as drive_tree;
#[cfg(feature = "gallery-app")]
pub use proton_gallery_app_rs as gallery_app;
#[cfg(feature = "gallery-drive")]
pub use proton_gallery_drive_rs as gallery_drive;
#[cfg(feature = "gallery")]
pub use proton_gallery_rs as gallery;
#[cfg(feature = "media")]
pub use proton_media_rs as media;
