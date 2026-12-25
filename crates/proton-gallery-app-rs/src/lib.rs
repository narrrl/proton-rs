//! Application services shared by the gallery frontends: the account and its
//! session, Photos synchronization, library queries, and media retrieval.
//!
//! The Android app reaches these through `pg-mobile`'s UniFFI adapter; the
//! desktop app calls them directly. Everything here is asynchronous and runs
//! on the caller's Tokio runtime. Presentation state (navigation, selection,
//! scroll position, dialogs) stays in each frontend.
//!
//! Work that outlives a sign-out must not publish results for the old
//! account. Each change of session raises the [`Generation`]; long work takes
//! the generation at its start and checks it with [`App::ensure_current`]
//! before it writes or returns.
use proton_gallery_drive_rs::auth::{AuthService, CredentialVault};
use proton_gallery_rs::catalog::Catalog;
use proton_gallery_rs::library::SourceKind;
use proton_gallery_rs::local::LocalLibrary;
use proton_sdk::config::ProtonClientConfiguration;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, RwLock,
    atomic::{AtomicU64, Ordering},
};

pub mod account;
pub mod albums;
pub mod config_sync;
#[cfg(target_os = "linux")]
pub mod desktop_auth;
pub mod drive_galleries;
mod error;
pub mod favorites;
pub mod fixtures;
pub mod library;
pub mod media;
pub mod places;
mod server_hidden;
pub mod sharing;
pub mod sync;
pub mod thumbnail_absence;
mod thumbnail_batches;
pub mod video;

pub use account::{AccountState, SignInStage};
pub use error::{Error, Result, remote};
pub use library::{KindFilter, MediaItem, Outline, OutlineFilter, StorageFilter, View};
pub use proton_gallery_drive_rs::client_configuration;
pub use sync::{PhotosSyncStatus, SyncProgress};

/// Which session a piece of work started under. Compare with
/// [`App::ensure_current`] before publishing its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(u64);

/// A running sync or scan, and what it has read so far. Only one of its kind
/// runs at a time, and signing out waits for it.
#[derive(Debug)]
pub struct Indexing<'a> {
    _running: tokio::sync::MutexGuard<'a, ()>,
    indexed: &'a AtomicU64,
}

impl<'a> Indexing<'a> {
    async fn start(running: &'a tokio::sync::Mutex<()>, indexed: &'a AtomicU64) -> Self {
        let running = running.lock().await;
        indexed.store(0, Ordering::Relaxed);
        Self {
            _running: running,
            indexed,
        }
    }

    /// Say how many items were read since the start.
    pub fn report(&self, indexed: u64) {
        self.indexed.store(indexed, Ordering::Relaxed);
    }
}

/// The shared application state. One per data directory.
pub struct App {
    pub catalog: Catalog,
    pub local: LocalLibrary,
    pub auth: AuthService,
    /// The Photos source of the signed-in account, once opened.
    photos: RwLock<Option<Arc<proton_gallery_drive_rs::photos::ProtonPhotosSource>>>,
    // Photos and Drive galleries sync independently; each has its own progress.
    photos_sync: tokio::sync::Mutex<()>,
    photos_indexed: AtomicU64,
    drive_sync: tokio::sync::Mutex<()>,
    configuration_sync: tokio::sync::Mutex<()>,
    configuration_poll: tokio::sync::Mutex<()>,
    drive_indexed: AtomicU64,
    backup_check: tokio::sync::Mutex<()>,
    /// Serializes restore, challenge continuations and account cleanup.
    transition: tokio::sync::Mutex<()>,
    /// Cleanup waits for operations to finish before forgetting catalog/files.
    operations: tokio::sync::RwLock<()>,
    cleanup: RwLock<Option<Option<proton_gallery_rs::model::AccountId>>>,
    generation: AtomicU64,
    /// Photos Proton said have no thumbnail ([`thumbnail_absence`]).
    thumbnail_absence: std::sync::Mutex<thumbnail_absence::ThumbnailAbsence>,
    /// Collects the thumbnails a grid asks for ([`thumbnail_batches`]).
    thumbnail_batches: thumbnail_batches::ThumbnailBatches,
    /// What the server's album hiding has to tell the user
    /// ([`App::take_server_hiding_notices`]).
    server_hiding: std::sync::Mutex<server_hidden::Notices>,
    root: PathBuf,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("data_dir", &self.root)
            .field("generation", &self.generation())
            .finish_non_exhaustive()
    }
}

impl App {
    /// Open (or create) the catalog in `data_dir`. Saved sessions are kept in
    /// `vault`; call [`App::restore_session`] to resume one. `base` says which
    /// app this is: see [`client_configuration`].
    pub async fn open(
        data_dir: impl Into<PathBuf>,
        vault: Arc<dyn CredentialVault>,
        base: ProtonClientConfiguration,
    ) -> Result<Self> {
        Self::open_with_auth(data_dir.into(), AuthService::new(vault, base)).await
    }

    /// [`open`](Self::open) for an app that can also sign in to servers
    /// other than Proton, through `connector`.
    pub async fn open_with_connector(
        data_dir: impl Into<PathBuf>,
        vault: Arc<dyn CredentialVault>,
        base: ProtonClientConfiguration,
        connector: Arc<dyn proton_gallery_drive_rs::connector::ServerConnector>,
    ) -> Result<Self> {
        let auth = AuthService::new(vault, base).with_connector(connector);
        Self::open_with_auth(data_dir.into(), auth).await
    }

    /// Open gallery services inside an application that already owns its
    /// session, such as proton-drive-linux.
    pub async fn open_embedded(
        data_dir: PathBuf,
        session: proton_sdk::session::ProtonApiSession,
        drive: proton_drive_rs::ProtonDriveClient,
        cancel: proton_gallery_rs::CancellationToken,
    ) -> Result<Self> {
        Self::embed(data_dir, session, drive, cancel, None).await
    }

    /// [`open_embedded`](Self::open_embedded) for a session on a server that
    /// hides albums itself, such as Axion: `privacy` is how the host reaches
    /// that server's hidden albums.
    pub async fn open_embedded_with_privacy(
        data_dir: PathBuf,
        session: proton_sdk::session::ProtonApiSession,
        drive: proton_drive_rs::ProtonDriveClient,
        cancel: proton_gallery_rs::CancellationToken,
        privacy: Arc<dyn proton_gallery_drive_rs::connector::AlbumPrivacy>,
    ) -> Result<Self> {
        Self::embed(data_dir, session, drive, cancel, Some(privacy)).await
    }

    async fn embed(
        data_dir: PathBuf,
        session: proton_sdk::session::ProtonApiSession,
        drive: proton_drive_rs::ProtonDriveClient,
        cancel: proton_gallery_rs::CancellationToken,
        privacy: Option<Arc<dyn proton_gallery_drive_rs::connector::AlbumPrivacy>>,
    ) -> Result<Self> {
        struct HostVault;
        impl CredentialVault for HostVault {
            fn load(&self) -> proton_gallery_drive_rs::auth::Result<Option<Vec<u8>>> {
                Ok(None)
            }
            fn save(&self, _: &[u8]) -> proton_gallery_drive_rs::auth::Result<()> {
                Err(proton_gallery_drive_rs::auth::AuthError(
                    "The host owns the session.",
                ))
            }
            fn clear(&self) -> proton_gallery_drive_rs::auth::Result<()> {
                Ok(())
            }
        }
        let mut auth = AuthService::embedded(Arc::new(HostVault), session, drive, cancel).await?;
        if let Some(privacy) = privacy {
            auth = auth.with_album_privacy(privacy);
        }
        Self::open_with_auth(data_dir, auth).await
    }

    async fn open_with_auth(root: PathBuf, auth: AuthService) -> Result<Self> {
        std::fs::create_dir_all(&root).map_err(Error::local)?;
        let catalog = Catalog::open(root.join("catalog.db")).await?;
        let local = LocalLibrary::open(root.join("device"), catalog.clone()).await?;
        catalog.register_source(LocalLibrary::source()?).await?;
        catalog
            .set_source_kind(LocalLibrary::source()?.id, SourceKind::Device)
            .await?;
        catalog
            .register_source(proton_gallery_rs::phone::phone_source()?)
            .await?;
        let cleanup = match std::fs::read(root.join("signout-pending.json")) {
            Ok(bytes) => Some(
                serde_json::from_slice(&bytes)
                    .map_err(|_| Error::message("Sign-out cleanup record is unreadable."))?,
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(Error::message("Sign-out cleanup record couldn’t be read.")),
        };
        Ok(Self {
            catalog,
            local,
            auth,
            photos: RwLock::new(None),
            photos_sync: tokio::sync::Mutex::new(()),
            photos_indexed: AtomicU64::new(0),
            drive_sync: tokio::sync::Mutex::new(()),
            configuration_sync: tokio::sync::Mutex::new(()),
            configuration_poll: tokio::sync::Mutex::new(()),
            drive_indexed: AtomicU64::new(0),
            backup_check: tokio::sync::Mutex::new(()),
            transition: tokio::sync::Mutex::new(()),
            operations: tokio::sync::RwLock::new(()),
            cleanup: RwLock::new(cleanup),
            generation: AtomicU64::new(0),
            thumbnail_absence: Default::default(),
            thumbnail_batches: Default::default(),
            server_hiding: Default::default(),
            root,
        })
    }

    /// The directory this app's data lives in.
    pub fn data_dir(&self) -> &Path {
        &self.root
    }

    /// How many photos the running or last Photos sync has read.
    pub fn photos_indexed(&self) -> u64 {
        self.photos_indexed.load(Ordering::Relaxed)
    }

    /// How many files the running or last scan of a Drive gallery has read.
    pub fn drive_indexed(&self) -> u64 {
        self.drive_indexed.load(Ordering::Relaxed)
    }

    /// Wait for a running Photos sync, then start counting a new one.
    pub async fn index_photos(&self) -> Indexing<'_> {
        Indexing::start(&self.photos_sync, &self.photos_indexed).await
    }

    /// Wait for a running Drive gallery scan, then start counting a new one.
    pub async fn index_drive(&self) -> Indexing<'_> {
        Indexing::start(&self.drive_sync, &self.drive_indexed).await
    }

    /// Wait for a running comparison of the phone with Proton Photos. Signing
    /// out waits while the guard is held.
    pub async fn check_backup(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.backup_check.lock().await
    }

    /// The current session's generation.
    pub fn generation(&self) -> Generation {
        Generation(self.generation.load(Ordering::SeqCst))
    }

    /// `Err(Stale)` when the session changed since `generation` was taken.
    pub fn ensure_current(&self, generation: Generation) -> Result<()> {
        if self.generation() == generation {
            Ok(())
        } else {
            Err(Error::Stale)
        }
    }

    /// Start a new generation: every result of the previous one is stale.
    fn advance(&self) -> Generation {
        self.thumbnail_absence().clear();
        Generation(self.generation.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::sync::Mutex;

    /// A vault in memory, which can be made to fail.
    #[derive(Default)]
    pub struct MemoryVault {
        pub saved: Mutex<Option<Vec<u8>>>,
        pub fail_clear: std::sync::atomic::AtomicBool,
    }

    impl CredentialVault for MemoryVault {
        fn load(&self) -> proton_gallery_drive_rs::auth::Result<Option<Vec<u8>>> {
            Ok(self.saved.lock().unwrap().clone())
        }
        fn save(&self, bytes: &[u8]) -> proton_gallery_drive_rs::auth::Result<()> {
            *self.saved.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
        fn clear(&self) -> proton_gallery_drive_rs::auth::Result<()> {
            if self.fail_clear.load(Ordering::Relaxed) {
                return Err(proton_gallery_drive_rs::auth::AuthError(
                    "Keyring locked. Retry cleanup.",
                ));
            }
            *self.saved.lock().unwrap() = None;
            Ok(())
        }
    }

    /// A saved session in the vault's format. Restoring it needs no network.
    pub fn saved_session(user: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "session_id": "session",
            "username": "someone",
            "user_id": user,
            "access_token": "access",
            "refresh_token": "refresh",
            "scopes": ["full"],
            "password_mode": 1,
            "key_passphrases": { "key": "passphrase" }
        }))
        .unwrap()
    }

    pub async fn app(vault: Arc<MemoryVault>) -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(dir.path(), vault, client_configuration("0.0.0"))
            .await
            .unwrap();
        (dir, app)
    }
}
