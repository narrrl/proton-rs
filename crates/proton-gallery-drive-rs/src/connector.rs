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

use async_trait::async_trait;
use proton_sdk::config::ProtonClientConfiguration;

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
}

/// Proton's connection: the app's configuration as it is.
pub(crate) fn proton(base: ProtonClientConfiguration) -> Connection {
    Connection {
        config: base,
        public_link_base: None,
        state: None,
    }
}
