//! Servers other than Proton.
//!
//! proton-rs talks to Proton. It never reads a server address and never
//! calls a server's own API: an app that can sign in elsewhere installs a
//! [`ServerConnector`] on [`AuthService`](crate::auth::AuthService), and the
//! connector decides what an address means and how to configure the SDK for
//! it. Without one, every sign-in is Proton's and a saved session on another
//! server is refused rather than sent to Proton.
//!
//! The server string and the connector's state are saved with the session
//! as they are; proton-rs only hands them back to the connector.
//!
//! A server's own features reach proton-rs the same way: the connector
//! offers them as traits (e.g. [`AlbumPrivacy`]) that it implements with
//! the server's API.

use std::sync::Arc;

use async_trait::async_trait;
use proton_sdk::config::ProtonClientConfiguration;
use proton_sdk::ids::NodeUid;
use proton_sdk::session::ProtonApiSession;

/// How a session reaches its server.
#[derive(Clone, Debug)]
pub struct Connection {
    /// The SDK configuration for the server.
    pub config: ProtonClientConfiguration,
    /// Where the server serves public links, for
    /// `ProtonDriveClient::with_public_link_base`; `None` keeps Proton's.
    pub public_link_base: Option<String>,
    /// Saved with the session and handed back to
    /// [`ServerConnector::resume`], e.g. a pinned key. Opaque to proton-rs.
    pub state: Option<String>,
}

/// Lets an app sign in to servers other than Proton. Its messages are shown
/// to the user as they are.
#[async_trait]
pub trait ServerConnector: Send + Sync {
    /// Read an address as the user typed it. `Ok(None)` means Proton.
    fn parse(&self, input: &str) -> Result<Option<String>, &'static str>;

    /// Prepare a fresh sign-in on `server` (as [`parse`](Self::parse)
    /// returned it), starting from `base`. May contact the server.
    async fn connect(
        &self,
        server: &str,
        base: ProtonClientConfiguration,
    ) -> Result<Connection, &'static str>;

    /// Rebuild a saved session's connection from what
    /// [`connect`](Self::connect) returned, without contacting the server:
    /// resuming works offline.
    fn resume(
        &self,
        server: &str,
        state: Option<&str>,
        base: ProtonClientConfiguration,
    ) -> Result<Connection, &'static str>;

    /// The server's own album hiding for a signed-in `session` on `server`,
    /// or `Ok(None)` when it has none (the default). A failure to find out
    /// is an error, never `None`: an app that took it for "none" would read
    /// hidden albums as deleted.
    async fn album_privacy(
        &self,
        server: &str,
        session: &ProtonApiSession,
    ) -> Result<Option<Arc<dyn AlbumPrivacy>>, &'static str> {
        let _ = (server, session);
        Ok(None)
    }
}

/// Albums a server keeps out of every Proton listing, as Axion's
/// `hidden-albums` does.
///
/// A hidden album's photos live in the album, out of the timeline, and the
/// album itself is missing from the album list and from events; both are
/// still read by ID through Proton's calls. So the app asks the server which
/// albums are hidden, and hides or shows one through it.
#[async_trait]
pub trait AlbumPrivacy: Send + Sync {
    /// Every hidden album of photos volume `volume`.
    async fn hidden_albums(&self, volume: &str) -> Result<Vec<NodeUid>, &'static str>;

    /// Hide `album` or show it again. Setting the value it already has does
    /// nothing. A shared album cannot be hidden.
    async fn set_hidden(&self, album: &NodeUid, hidden: bool) -> Result<(), &'static str>;

    /// Hide `album`, leaving photos that cannot be hidden (shared ones, for
    /// example) in the timeline instead of refusing. Returns how many
    /// stayed there. The default hides all or nothing with
    /// [`set_hidden`](Self::set_hidden).
    async fn hide(&self, album: &NodeUid) -> Result<usize, &'static str> {
        self.set_hidden(album, true).await.map(|()| 0)
    }

    /// The trashed photos of hidden albums in photos volume `volume`, which
    /// Proton's trash listing leaves out. Restoring one puts it back into
    /// its hidden album. The default lists none.
    async fn hidden_trash(&self, volume: &str) -> Result<Vec<NodeUid>, &'static str> {
        let _ = volume;
        Ok(Vec::new())
    }
}

/// Proton's connection: the app's configuration as it is.
pub(crate) fn proton(base: ProtonClientConfiguration) -> Connection {
    Connection {
        config: base,
        public_link_base: None,
        state: None,
    }
}
