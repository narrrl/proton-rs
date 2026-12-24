//! Single-account authentication. Passwords live only in a pending attempt;
//! only tokens and derived key passphrases enter the platform secret vault.
use proton_auth_rs::{SecretStore, SessionKeeper};
use proton_drive_rs::ProtonDriveClient;
use proton_gallery_rs::{CancellationToken, model::AccountId};
use proton_sdk::{
    api::{HumanVerificationCredential, ResponseCode},
    config::ProtonClientConfiguration,
    error::ProtonError,
    login::{self, LoginError, Step},
    session::{PasswordMode, ProtonApiSession, ResumeParameters},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

use crate::connector::{self, Connection, ServerConnector};
use crate::held::{lock, read, write};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct AuthError(pub &'static str);
pub type Result<T> = std::result::Result<T, AuthError>;
pub trait CredentialVault: Send + Sync {
    fn load(&self) -> Result<Option<Vec<u8>>>;
    fn save(&self, bytes: &[u8]) -> Result<()>;
    fn clear(&self) -> Result<()>;
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    SignedOut,
    SecondFactor,
    MailboxPassword,
    Verification,
    Connected,
}
#[derive(Clone, Default)]
pub struct Status {
    pub stage: Stage,
    pub username: String,
    pub verification_url: Option<String>,
    pub persistence_failed: bool,
}
#[derive(Clone)]
pub struct Account {
    pub id: AccountId,
    pub session: ProtonApiSession,
    pub drive: ProtonDriveClient,
    pub cancel: CancellationToken,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    session_id: String,
    username: String,
    user_id: String,
    access_token: String,
    refresh_token: String,
    scopes: Vec<String>,
    password_mode: u8,
    key_passphrases: HashMap<String, String>,
    /// The server, as the app's [`ServerConnector`] named it; absent for
    /// Proton, so a Proton session is saved exactly as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<String>,
    /// The connector's own state for that server (e.g. a pinned key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server_state: Option<String>,
}
impl Drop for Saved {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
        for value in self.key_passphrases.values_mut() {
            value.zeroize();
        }
    }
}
impl Saved {
    fn restore(
        &self,
        base: &ProtonClientConfiguration,
        connector: Option<&dyn ServerConnector>,
    ) -> Result<(ProtonApiSession, ProtonDriveClient, Connection)> {
        if self.version != 1
            || !matches!(self.password_mode, 1 | 2)
            || self.key_passphrases.is_empty()
        {
            return Err(AuthError("This saved session needs a fresh sign-in."));
        }
        let params = ResumeParameters {
            session_id: self.session_id.clone().into(),
            username: self.username.clone(),
            user_id: self.user_id.clone().into(),
            access_token: self.access_token.clone(),
            refresh_token: self.refresh_token.clone(),
            scopes: self.scopes.clone(),
            is_waiting_for_second_factor_code: false,
            password_mode: PasswordMode::from_wire(self.password_mode.into()),
        };
        let connection = match (self.server.as_deref(), connector) {
            (None, _) => connector::proton(base.clone()),
            // Never resume another server's session against Proton.
            (Some(_), None) => {
                return Err(AuthError(
                    "This saved session is on a server this app can’t open. Sign in again.",
                ));
            }
            (Some(server), Some(connector)) => connector
                .resume(server, self.server_state.as_deref(), base.clone())
                .map_err(AuthError)?,
        };
        let session = ProtonApiSession::resume(connection.config.clone(), params)
            .map_err(|_| AuthError("The saved session couldn’t be restored. Sign in again."))?;
        let mut drive = ProtonDriveClient::with_key_passphrases(
            &session,
            self.key_passphrases
                .iter()
                .map(|(id, p)| (id.as_str(), p.as_bytes()))
                .collect(),
        );
        if let Some(base) = connection.public_link_base.as_deref() {
            drive = drive.with_public_link_base(base);
        }
        Ok((session, drive, connection))
    }
    fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        serde_json::to_vec(self)
            .map(Zeroizing::new)
            .map_err(|_| AuthError("The session couldn’t be saved securely."))
    }
}
/// The app's vault, as the shared session keeper takes it. It holds one
/// session, so the key names nothing.
struct VaultStore(Arc<dyn CredentialVault>);
impl SecretStore for VaultStore {
    fn set(&self, _: &str, value: &str) -> proton_auth_rs::Result<()> {
        self.0.save(value.as_bytes()).map_err(store_error)
    }
    fn get(&self, _: &str) -> proton_auth_rs::Result<Option<String>> {
        let Some(bytes) = self.0.load().map_err(store_error)?.map(Zeroizing::new) else {
            return Ok(None);
        };
        std::str::from_utf8(&bytes)
            .map(|text| Some(text.to_owned()))
            .map_err(|_| proton_auth_rs::Error::Store("not text".into()))
    }
    fn delete(&self, _: &str) -> proton_auth_rs::Result<()> {
        self.0.clear().map_err(store_error)
    }
}
fn store_error(error: AuthError) -> proton_auth_rs::Error {
    proton_auth_rs::Error::Store(error.to_string())
}
#[derive(Default)]
struct State {
    pending: Option<login::Pending>,
    verification: Option<(String, Zeroizing<Vec<u8>>)>,
    account: Option<Account>,
    /// The server of the attempt or account: `None` is Proton.
    server: Option<String>,
    /// How the attempt or account reaches it.
    connection: Option<Connection>,
}
pub struct AuthService {
    /// How the app introduces itself; every connection starts from it.
    base: ProtonClientConfiguration,
    vault: Arc<dyn CredentialVault>,
    /// Saves renewed tokens while an account is connected. A commit, a
    /// cancellation and a sign-out share this lock.
    keeper: Mutex<Option<SessionKeeper>>,
    state: tokio::sync::Mutex<State>,
    status: Arc<RwLock<Status>>,
    active_id: RwLock<Option<AccountId>>,
    cancel: RwLock<CancellationToken>,
    /// The signed-in or signing-in account's server, readable without the
    /// state lock: `None` is Proton.
    server: RwLock<Option<String>>,
    /// The account's SDK configuration, readable without the state lock.
    config: RwLock<Option<ProtonClientConfiguration>>,
    /// Reaches servers other than Proton; `None` signs in to Proton only.
    connector: Option<Arc<dyn ServerConnector>>,
    /// The embedding host's album hiding, for a session it owns.
    privacy: Option<Arc<dyn connector::AlbumPrivacy>>,
}
impl AuthService {
    /// `base` says which app this is: see
    /// [`client_configuration`](crate::client_configuration).
    pub fn new(vault: Arc<dyn CredentialVault>, base: ProtonClientConfiguration) -> Self {
        Self {
            base,
            vault,
            keeper: Mutex::new(None),
            state: tokio::sync::Mutex::new(State::default()),
            status: Arc::new(RwLock::new(Status::default())),
            active_id: RwLock::new(None),
            cancel: RwLock::new(CancellationToken::new()),
            server: RwLock::new(None),
            config: RwLock::new(None),
            connector: None,
            privacy: None,
        }
    }
    /// Let sign-ins and saved sessions reach servers other than Proton
    /// through `connector`. Without one, only Proton.
    pub fn with_connector(mut self, connector: Arc<dyn ServerConnector>) -> Self {
        self.connector = Some(connector);
        self
    }
    /// Hide albums through `privacy`: for an embedding host whose session
    /// is on a server that hides albums itself (see
    /// [`embedded`](Self::embedded)), where no connector is involved.
    pub fn with_album_privacy(mut self, privacy: Arc<dyn connector::AlbumPrivacy>) -> Self {
        self.privacy = Some(privacy);
        self
    }
    /// Whether this service can sign in anywhere but Proton.
    pub fn has_connector(&self) -> bool {
        self.connector.is_some()
    }
    /// Read a server address as the user typed it: `None` is Proton. Without
    /// a connector, anything but an empty address or `proton` is refused.
    pub fn parse_server(&self, input: &str) -> Result<Option<String>> {
        match &self.connector {
            Some(connector) => connector.parse(input).map_err(AuthError),
            None if input.trim().is_empty() || input.trim().eq_ignore_ascii_case("proton") => {
                Ok(None)
            }
            None => Err(AuthError("This app signs in to Proton only.")),
        }
    }
    /// The server the account is on, as its connector named it, or `None`
    /// for Proton.
    pub fn server(&self) -> Option<String> {
        read(&self.server).clone()
    }
    /// The album hiding `account`'s server offers: the embedding host's, or
    /// the connector's. `Ok(None)` on Proton and on servers without it.
    pub async fn album_privacy(
        &self,
        account: &Account,
    ) -> Result<Option<Arc<dyn connector::AlbumPrivacy>>> {
        if let Some(privacy) = &self.privacy {
            return Ok(Some(privacy.clone()));
        }
        let (Some(connector), Some(server)) = (&self.connector, self.server()) else {
            return Ok(None);
        };
        connector
            .album_privacy(&server, &account.session)
            .await
            .map_err(AuthError)
    }
    /// The SDK configuration of the signed-in account, or the app's for Proton
    /// when no one is signed in.
    pub fn client_configuration(&self) -> ProtonClientConfiguration {
        read(&self.config)
            .clone()
            .unwrap_or_else(|| self.base.clone())
    }
    /// Use the session of an app that embeds this one, without installing a
    /// second token refresh callback.
    pub async fn embedded(
        vault: Arc<dyn CredentialVault>,
        session: ProtonApiSession,
        drive: ProtonDriveClient,
        cancel: CancellationToken,
    ) -> Result<Self> {
        let service = Self::new(vault, session.http().config().clone());
        let id = AccountId::new(session.user_id().as_str())
            .map_err(|_| AuthError("The host account is invalid."))?;
        let username = session.username().to_owned();
        service.state.lock().await.account = Some(Account {
            id: id.clone(),
            session,
            drive,
            cancel: cancel.clone(),
        });
        *write(&service.active_id) = Some(id);
        *write(&service.cancel) = cancel;
        service.publish(Stage::Connected, username, None);
        Ok(service)
    }

    pub fn status(&self) -> Status {
        let mut value = read(&self.status).clone();
        value.persistence_failed = lock(&self.keeper)
            .as_ref()
            .is_some_and(SessionKeeper::is_unsaved);
        value
    }
    pub fn account_id(&self) -> Option<AccountId> {
        let status = read(&self.status);
        if status.stage != Stage::Connected {
            return None;
        }
        // The immutable account ID is stored separately from the display username.
        read(&self.active_id).clone()
    }
    fn publish(&self, stage: Stage, username: String, url: Option<String>) {
        *write(&self.status) = Status {
            stage,
            username,
            verification_url: url,
            persistence_failed: false,
        };
    }
    /// Save the tokens `session` renews. The vault holds it with `refresh`.
    fn keep(&self, session: &ProtonApiSession, refresh: &str) -> SessionKeeper {
        SessionKeeper::attach(session, VaultStore(self.vault.clone()), "session", refresh)
    }
    pub async fn restore(&self) -> Result<()> {
        let mut state = self.state.lock().await;
        if state.account.is_some() {
            return Ok(());
        }
        let Some(bytes) = self.vault.load()?.map(Zeroizing::new) else {
            return Ok(());
        };
        if bytes.len() > 1024 * 1024 {
            return Err(AuthError("The saved session is unreadable. Sign in again."));
        }
        let saved: Saved = serde_json::from_slice(&bytes)
            .map_err(|_| AuthError("The saved session is unreadable. Sign in again."))?;
        let (session, drive, connection) = saved.restore(&self.base, self.connector.as_deref())?;
        let id = AccountId::new(saved.user_id.clone())
            .map_err(|_| AuthError("The saved account is invalid."))?;
        state.server = saved.server.clone();
        *write(&self.server) = saved.server.clone();
        *write(&self.config) = Some(connection.config.clone());
        state.connection = Some(connection);
        *lock(&self.keeper) = Some(self.keep(&session, &saved.refresh_token));
        let cancel = read(&self.cancel).clone();
        state.account = Some(Account {
            id: id.clone(),
            session,
            drive,
            cancel,
        });
        *write(&self.active_id) = Some(id);
        self.publish(Stage::Connected, saved.username.clone(), None);
        Ok(())
    }
    pub async fn account(&self) -> Result<Account> {
        self.state
            .lock()
            .await
            .account
            .clone()
            .filter(|a| !a.cancel.is_cancelled())
            .ok_or(AuthError("Sign in to your Proton account first."))
    }
    /// Interrupt an attempt/request immediately, before waiting for the state mutex.
    pub fn cancel(&self) {
        read(&self.cancel).cancel();
    }
    /// Interrupt a challenge without racing a successful account commit.
    pub fn cancel_pending(&self) {
        let _keeper = lock(&self.keeper);
        if read(&self.status).stage != Stage::Connected {
            self.cancel();
        }
    }
    pub async fn reset(&self, sign_out: bool) -> Result<()> {
        // Serialize with refresh saves. A late refresh can never recreate a cleared session.
        let mut cleanup_error = None;
        {
            let mut keeper = lock(&self.keeper);
            // Closing a dialog can race successful sign-in. A completed account
            // must remain usable; commit and cancellation share this lock.
            if !sign_out && read(&self.status).stage == Stage::Connected {
                return Ok(());
            }
            self.cancel();
            if let Some(keeper) = keeper.take() {
                keeper.retire();
            }
            if sign_out {
                cleanup_error = self.vault.clear().err();
            }
        }
        let mut state = self.state.lock().await;
        let old = state
            .account
            .take()
            .map(|a| a.session)
            .or_else(|| state.pending.take().map(|p| p.session().clone()));
        *state = State::default();
        *write(&self.active_id) = None;
        *write(&self.server) = None;
        *write(&self.config) = None;
        *write(&self.cancel) = CancellationToken::new();
        self.publish(Stage::SignedOut, String::new(), None);
        // Revocation is best effort, after local sign-out. Offline sign-out remains immediate.
        if let Some(session) = old {
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(8), session.end()).await;
            });
        }
        cleanup_error.map_or(Ok(()), Err)
    }
    pub async fn begin(
        &self,
        username: String,
        password: Vec<u8>,
        answer: Option<String>,
    ) -> Result<()> {
        let server = if answer.is_some() {
            // A verification answer continues the attempt on its server.
            self.state.lock().await.server.clone()
        } else {
            None
        };
        self.begin_at(server, username, password, answer).await
    }
    /// [`begin`](Self::begin) on a server: `None` is Proton, otherwise what
    /// [`parse_server`](Self::parse_server) returned.
    pub async fn begin_at(
        &self,
        server: Option<String>,
        username: String,
        password: Vec<u8>,
        answer: Option<String>,
    ) -> Result<()> {
        let mut state = self.state.lock().await;
        if state.account.is_some() {
            return Err(AuthError("Sign out before changing accounts."));
        }
        if answer.is_none() {
            state.connection = None;
            state.server = server;
        }
        let server = state.server.clone();
        *write(&self.server) = server.clone();
        let password = Zeroizing::new(password);
        let (username, password) = if answer.is_some() {
            state
                .verification
                .take()
                .ok_or(AuthError("Start sign-in again to verify this attempt."))?
        } else {
            if username.trim().is_empty()
                || password.is_empty()
                || username.len() > 512
                || password.len() > 4096
            {
                return Err(AuthError("Enter your Proton username and password."));
            }
            state.pending = None;
            state.verification = None;
            self.publish(Stage::SignedOut, username.trim().to_owned(), None);
            (username.trim().to_owned(), password)
        };
        let Ok(text) = std::str::from_utf8(&password) else {
            self.publish(Stage::SignedOut, username, None);
            return Err(AuthError("Enter your Proton username and password."));
        };
        let cancel = read(&self.cancel).clone();
        let connection = match (state.connection.clone(), server.as_deref()) {
            (Some(connection), _) => connection,
            (None, None) => connector::proton(self.base.clone()),
            (None, Some(server)) => {
                let Some(connector) = self.connector.clone() else {
                    self.publish(Stage::SignedOut, username, None);
                    return Err(AuthError("This app signs in to Proton only."));
                };
                let connected = bounded(&cancel, connector.connect(server, self.base.clone()))
                    .await
                    .and_then(|result| result.map_err(AuthError));
                match connected {
                    Ok(connection) => connection,
                    Err(e) => {
                        self.publish(Stage::SignedOut, username, None);
                        return Err(e);
                    }
                }
            }
        };
        state.connection = Some(connection.clone());
        let mut credential = answer.map(HumanVerificationCredential::captcha);
        let result = bounded(
            &cancel,
            login::begin(
                connection.config.clone(),
                &username,
                text,
                credential.as_ref(),
            ),
        )
        .await;
        if let Some(ref mut c) = credential {
            c.token.zeroize();
        }
        match result {
            Ok(Ok(step)) => self.enter(&mut state, step, &cancel).await,
            Ok(Err(LoginError::HumanVerification(challenge))) => {
                // Construct a captcha-only URL; never interpolate server method names into URLs.
                let challenge = proton_sdk::api::HumanVerification {
                    token: challenge.token,
                    methods: vec!["captcha".into()],
                };
                // A server's challenge goes to that server's page only:
                // never another server's token to Proton's.
                let Some(url) = challenge.verification_url_for(&connection.config) else {
                    self.publish(Stage::SignedOut, username, None);
                    return Err(AuthError(
                        "This server asked for a verification this app can’t show.",
                    ));
                };
                state.verification = Some((username.clone(), password));
                self.publish(Stage::Verification, username, Some(url));
                Ok(())
            }
            Ok(Err(e)) => {
                self.publish(Stage::SignedOut, username, None);
                Err(refused(&e))
            }
            Err(e) => {
                self.publish(Stage::SignedOut, username, None);
                Err(e)
            }
        }
    }
    pub async fn second_factor(&self, code: String) -> Result<()> {
        let code = Zeroizing::new(code);
        if code.len() != 6 || !code.bytes().all(|c| c.is_ascii_digit()) {
            return Err(AuthError(
                "Enter the six-digit code from your authenticator.",
            ));
        }
        let mut state = self.state.lock().await;
        let pending = state
            .pending
            .take()
            .ok_or(AuthError("Start sign-in again."))?;
        let cancel = read(&self.cancel).clone();
        let Ok(Ok(step)) = bounded(&cancel, pending.second_factor(&code)).await else {
            self.publish(Stage::SignedOut, String::new(), None);
            return Err(AuthError(
                "The code wasn’t accepted. Sign in again with a fresh code.",
            ));
        };
        self.enter(&mut state, step, &cancel).await
    }
    /// Keep the pending sign-in and show what it needs next.
    async fn enter(&self, state: &mut State, step: Step, cancel: &CancellationToken) -> Result<()> {
        let (stage, pending, unlock_now) = match step {
            Step::SecondFactor(p) => (Stage::SecondFactor, p, false),
            Step::MailboxPassword(p) => (Stage::MailboxPassword, p, false),
            // A failed unlock or vault write can retry with the already verified session.
            Step::Unlock(p) => (Stage::MailboxPassword, p, true),
        };
        self.publish(stage, pending.session().username().to_owned(), None);
        state.pending = Some(pending);
        if unlock_now {
            self.finish(state, None, cancel).await
        } else {
            Ok(())
        }
    }
    pub async fn mailbox_password(&self, password: Vec<u8>) -> Result<()> {
        let password = Zeroizing::new(password);
        if password.is_empty() || password.len() > 4096 {
            return Err(AuthError("Enter your mailbox password."));
        }
        let mut state = self.state.lock().await;
        let cancel = read(&self.cancel).clone();
        self.finish(&mut state, Some(password), &cancel).await
    }
    async fn finish(
        &self,
        state: &mut State,
        password: Option<Zeroizing<Vec<u8>>>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let pending = state
            .pending
            .as_ref()
            .ok_or(AuthError("Start sign-in again."))?;
        let unlocked = bounded(cancel, async {
            match password.as_deref() {
                // The login password; the pending sign-in holds it.
                None => pending.unlock().await,
                Some(password) => match std::str::from_utf8(password) {
                    Ok(password) => pending.mailbox_password(password).await,
                    Err(_) => Err(LoginError::WrongMailboxPassword),
                },
            }
        })
        .await?
        .map_err(|e| refused(&e))?;
        let key_passphrases = unlocked
            .key_passphrases
            .iter()
            .map(|(id, p)| {
                String::from_utf8(p.to_vec())
                    .map(|p| (id.to_owned(), p))
                    .map_err(|_| friendly(&ProtonError::invalid_operation("invalid derived key")))
            })
            .collect::<Result<HashMap<_, _>>>()?;
        let params = unlocked.resume_parameters().await;
        let saved = Saved {
            version: 1,
            // Proton's numbers are 1 and 2.
            password_mode: params.password_mode.to_wire() as u8,
            session_id: params.session_id.as_str().to_owned(),
            username: params.username,
            user_id: params.user_id.as_str().to_owned(),
            access_token: params.access_token,
            refresh_token: params.refresh_token,
            scopes: params.scopes,
            key_passphrases,
            server: state.server.clone(),
            server_state: state
                .connection
                .as_ref()
                .and_then(|connection| connection.state.clone()),
        };
        let (resumed, drive, connection) = saved.restore(&self.base, self.connector.as_deref())?;
        let id = AccountId::new(saved.user_id.clone())
            .map_err(|_| AuthError("Invalid account identifier."))?;
        {
            let mut keeper = lock(&self.keeper);
            if cancel.is_cancelled() {
                return Err(AuthError("Sign-in cancelled."));
            }
            self.vault.save(&saved.encode()?)?;
            *keeper = Some(self.keep(&resumed, &saved.refresh_token));
            state.account = Some(Account {
                id: id.clone(),
                session: resumed,
                drive,
                cancel: cancel.clone(),
            });
            state.pending = None;
            state.verification = None;
            *write(&self.config) = Some(connection.config.clone());
            state.connection = Some(connection);
            *write(&self.active_id) = Some(id);
            self.publish(Stage::Connected, saved.username.clone(), None);
        }
        Ok(())
    }
}
async fn bounded<T>(
    cancel: &CancellationToken,
    work: impl std::future::Future<Output = T>,
) -> Result<T> {
    tokio::select! {biased; _=cancel.cancelled()=>Err(AuthError("Request cancelled.")), result=tokio::time::timeout(Duration::from_secs(90),work)=>result.map_err(|_|AuthError("Proton took too long to respond. Check your connection and try again."))}
}
/// The full cause chain of an error, for diagnostics only. Never shown to the
/// user: the friendly message is what the interface displays.
pub fn cause_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// A failed sign-in step as a fixed message. Never the server's own text,
/// which is what [`LoginError::Rejected`] carries.
fn refused(error: &LoginError) -> AuthError {
    match error {
        LoginError::Proton(error) => friendly(error),
        LoginError::SecurityKeyOnly => AuthError(
            "This account requires a security key. Enable an authenticator app in Proton settings to sign in here.",
        ),
        LoginError::Blocked(_) => AuthError(
            "Proton blocked this sign-in attempt. Try again later or check your account in Proton’s app.",
        ),
        LoginError::WrongCode(_) => {
            AuthError("The code wasn’t accepted. Sign in again with a fresh code.")
        }
        LoginError::WrongMailboxPassword => friendly(&ProtonError::KeysLocked),
        LoginError::HumanVerification(_) => {
            AuthError("Proton requires a verification method this app doesn’t support yet.")
        }
        _ => AuthError("Sign-in couldn’t be completed. Check your details and try again."),
    }
}

fn friendly(error: &ProtonError) -> AuthError {
    // Transport and unclassified failures collapse into one generic message;
    // log the real cause (DNS, TLS, timeout, ...) so it can be diagnosed.
    // Request URLs and status codes appear here, never credentials.
    if !matches!(error, ProtonError::KeysLocked | ProtonError::Api(_)) {
        tracing::warn!("sign-in failed: {}", cause_chain(error));
    }
    AuthError(match error {
        ProtonError::Transport(_) => "Couldn’t reach Proton. Check your connection and try again.",
        ProtonError::KeysLocked => {
            "That password didn’t unlock your account. Check your mailbox password."
        }
        ProtonError::Api(e) if e.code == ResponseCode::TooManyRequests => {
            "Too many attempts. Wait a little before trying again."
        }
        ProtonError::Api(e) if e.code == ResponseCode::Blocked => {
            "Proton blocked this sign-in attempt. Try again later or check your account in Proton’s app."
        }
        ProtonError::Api(e) if e.is_human_verification_required() => {
            "Proton requires a verification method this app doesn’t support yet."
        }
        ProtonError::Api(e) if e.is_unauthorized() || e.is_invalid_refresh_token() => {
            "Your session expired. Sign out and sign in again."
        }
        _ => "Sign-in couldn’t be completed. Check your details and try again.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proton_sdk::http::Tokens;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[derive(Default)]
    struct Vault {
        bytes: Mutex<Option<Vec<u8>>>,
        fail: AtomicBool,
        fail_clear: AtomicBool,
    }
    impl CredentialVault for Vault {
        fn load(&self) -> Result<Option<Vec<u8>>> {
            Ok(self.bytes.lock().unwrap().clone())
        }
        fn save(&self, b: &[u8]) -> Result<()> {
            if self.fail.load(Ordering::Relaxed) {
                return Err(AuthError("disk full"));
            }
            *self.bytes.lock().unwrap() = Some(b.to_vec());
            Ok(())
        }
        fn clear(&self) -> Result<()> {
            if self.fail_clear.load(Ordering::Relaxed) {
                return Err(AuthError("keyring locked"));
            }
            *self.bytes.lock().unwrap() = None;
            Ok(())
        }
    }
    fn service(vault: Arc<Vault>) -> AuthService {
        AuthService::new(vault, crate::client_configuration("1.2.3"))
    }
    fn saved() -> Saved {
        Saved {
            version: 1,
            session_id: "session".into(),
            username: "test-user".into(),
            user_id: "immutable-id".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            scopes: vec!["full".into()],
            password_mode: 1,
            key_passphrases: HashMap::from([("key".into(), "derived-unlock-key".into())]),
            server: None,
            server_state: None,
        }
    }
    /// Takes `https://` addresses as servers and remembers what it was
    /// handed back on resume.
    #[derive(Default)]
    struct TestConnector {
        resumed_with: Mutex<Option<Option<String>>>,
    }
    #[async_trait::async_trait]
    impl ServerConnector for TestConnector {
        fn parse(&self, input: &str) -> std::result::Result<Option<String>, &'static str> {
            match input.trim() {
                "" | "proton" => Ok(None),
                url if url.starts_with("https://") => Ok(Some(url.to_owned())),
                _ => Err("Enter the server’s address."),
            }
        }
        async fn connect(
            &self,
            _server: &str,
            _base: proton_sdk::config::ProtonClientConfiguration,
        ) -> std::result::Result<Connection, &'static str> {
            Err("offline")
        }
        fn resume(
            &self,
            server: &str,
            state: Option<&str>,
            base: proton_sdk::config::ProtonClientConfiguration,
        ) -> std::result::Result<Connection, &'static str> {
            *self.resumed_with.lock().unwrap() = Some(state.map(str::to_owned));
            Ok(Connection {
                config: base.with_base_url(server),
                public_link_base: Some(server.to_owned()),
                state: state.map(str::to_owned),
            })
        }
    }
    #[test]
    fn a_proton_session_saves_without_a_server_field() {
        let payload: serde_json::Value =
            serde_json::from_slice(&saved().encode().unwrap()).unwrap();
        assert!(payload.get("server").is_none());
    }
    #[tokio::test]
    async fn a_session_on_another_server_resumes_through_the_connector() {
        let vault = Arc::new(Vault::default());
        let mut on_server = saved();
        on_server.server = Some("https://drive.example.org/".into());
        on_server.server_state = Some("pinned-key".into());
        vault.save(&on_server.encode().unwrap()).unwrap();
        let connector = Arc::new(TestConnector::default());
        let auth = service(vault.clone()).with_connector(connector.clone());
        auth.restore().await.unwrap();
        assert_eq!(
            *connector.resumed_with.lock().unwrap(),
            Some(Some("pinned-key".into()))
        );
        assert_eq!(auth.server().as_deref(), Some("https://drive.example.org/"));
        let account = auth.account().await.unwrap();
        assert_eq!(
            account.session.http().config().base_url,
            "https://drive.example.org/"
        );
        assert_eq!(
            auth.client_configuration().base_url,
            "https://drive.example.org/"
        );
        auth.reset(true).await.unwrap();
        assert_eq!(auth.server(), None);
        assert_eq!(
            auth.client_configuration().base_url,
            super::super::client_configuration("1.2.3").base_url
        );
    }
    #[tokio::test]
    async fn a_panic_under_a_lock_leaves_the_account_usable() {
        let vault = Arc::new(Vault::default());
        vault.save(&saved().encode().unwrap()).unwrap();
        let auth = Arc::new(service(vault));
        let panicking = auth.clone();
        std::thread::spawn(move || {
            let _keeper = panicking.keeper.lock().unwrap();
            let _status = panicking.status.write().unwrap();
            let _cancel = panicking.cancel.write().unwrap();
            panic!("while holding the locks");
        })
        .join()
        .unwrap_err();
        auth.restore().await.unwrap();
        assert!(auth.account().await.is_ok());
        assert_eq!(auth.status().stage, Stage::Connected);
        auth.reset(true).await.unwrap();
        assert_eq!(auth.status().stage, Stage::SignedOut);
    }
    #[tokio::test]
    async fn without_a_connector_a_session_on_another_server_is_never_sent_to_proton() {
        let vault = Arc::new(Vault::default());
        let mut on_server = saved();
        on_server.server = Some("https://drive.example.org/".into());
        vault.save(&on_server.encode().unwrap()).unwrap();
        let auth = service(vault);
        assert!(auth.restore().await.is_err());
        assert_eq!(auth.server(), None);
        assert!(auth.account().await.is_err());
    }
    #[test]
    fn without_a_connector_only_proton_is_a_server() {
        let auth = service(Arc::new(Vault::default()));
        assert!(!auth.has_connector());
        assert_eq!(auth.parse_server("").unwrap(), None);
        assert_eq!(auth.parse_server(" Proton ").unwrap(), None);
        assert!(auth.parse_server("https://drive.example.org").is_err());
        let auth =
            service(Arc::new(Vault::default())).with_connector(Arc::new(TestConnector::default()));
        assert_eq!(
            auth.parse_server("https://drive.example.org")
                .unwrap()
                .as_deref(),
            Some("https://drive.example.org")
        );
    }
    #[tokio::test]
    async fn a_failed_connect_ends_the_attempt_without_contacting_proton() {
        let auth =
            service(Arc::new(Vault::default())).with_connector(Arc::new(TestConnector::default()));
        let error = auth
            .begin_at(
                Some("https://drive.example.org".into()),
                "alice".into(),
                b"password".to_vec(),
                None,
            )
            .await
            .err()
            .unwrap();
        assert_eq!(error.0, "offline");
        assert_eq!(auth.status().stage, Stage::SignedOut);
    }
    #[test]
    fn a_session_state_round_trips_and_is_absent_for_proton() {
        let mut on_server = saved();
        on_server.server = Some("https://drive.example.org/".into());
        on_server.server_state = Some("pinned-key".into());
        let decoded: Saved = serde_json::from_slice(&on_server.encode().unwrap()).unwrap();
        assert_eq!(decoded.server_state.as_deref(), Some("pinned-key"));
        let payload: serde_json::Value =
            serde_json::from_slice(&saved().encode().unwrap()).unwrap();
        assert!(payload.get("server_state").is_none());
    }
    fn tokens() -> Tokens {
        Tokens {
            access_token: "rotated-access".into(),
            refresh_token: "rotated-refresh".into(),
        }
    }
    #[tokio::test]
    async fn resume_is_offline_and_preserves_immutable_identity_without_a_password() {
        let vault = Arc::new(Vault::default());
        vault.save(&saved().encode().unwrap()).unwrap();
        let auth = service(vault.clone());
        auth.restore().await.unwrap();
        assert_eq!(auth.status().stage, Stage::Connected);
        assert_eq!(auth.account_id().unwrap().as_str(), "immutable-id");
        let payload: serde_json::Value =
            serde_json::from_slice(&vault.load().unwrap().unwrap()).unwrap();
        assert!(payload.get("password").is_none());
        assert!(payload.get("mailbox_password").is_none());
        // A late dialog dismissal must not cancel a just-committed account.
        auth.cancel_pending();
        auth.reset(false).await.unwrap();
        assert!(auth.account().await.is_ok());
        assert!(vault.load().unwrap().is_some());
        auth.cancel();
        assert!(auth.account().await.is_err());
    }
    async fn restored(vault: &Arc<Vault>) -> (AuthService, SessionKeeper) {
        vault.save(&saved().encode().unwrap()).unwrap();
        let auth = service(vault.clone());
        auth.restore().await.unwrap();
        let keeper = lock(&auth.keeper).clone().unwrap();
        (auth, keeper)
    }
    fn held(vault: &Vault) -> Saved {
        serde_json::from_slice(&vault.load().unwrap().unwrap()).unwrap()
    }
    #[tokio::test]
    async fn late_token_refresh_cannot_resurrect_a_signed_out_account() {
        let vault = Arc::new(Vault::default());
        let (auth, keeper) = restored(&vault).await;
        keeper.renewed(tokens());
        assert_eq!(held(&vault).refresh_token, "rotated-refresh");
        auth.reset(true).await.unwrap();
        keeper.renewed(tokens());
        assert!(vault.load().unwrap().is_none());
        assert!(auth.account_id().is_none());
    }
    #[tokio::test]
    async fn refresh_persistence_failures_surface_until_the_save_succeeds() {
        let vault = Arc::new(Vault::default());
        let (auth, keeper) = restored(&vault).await;
        vault.fail.store(true, Ordering::Relaxed);
        keeper.renewed(tokens());
        assert!(auth.status().persistence_failed);
        vault.fail.store(false, Ordering::Relaxed);
        keeper.flush().unwrap();
        assert!(!auth.status().persistence_failed);
        let restored = held(&vault);
        assert_eq!(restored.refresh_token, "rotated-refresh");
        assert_eq!(restored.key_passphrases, saved().key_passphrases);
    }
    #[tokio::test]
    async fn corrupt_or_future_session_is_reported_without_deleting_the_blob() {
        let vault = Arc::new(Vault::default());
        vault.save(b"corrupt").unwrap();
        let auth = service(vault.clone());
        assert!(auth.restore().await.is_err());
        assert!(vault.load().unwrap().is_some());
        let mut future = saved();
        future.version = 2;
        vault.save(&future.encode().unwrap()).unwrap();
        assert!(auth.restore().await.is_err());
        assert_eq!(auth.status().stage, Stage::SignedOut);
    }
    #[test]
    fn api_errors_never_echo_server_payloads() {
        let e = ProtonError::Api(proton_sdk::error::ProtonApiError {
            code: ResponseCode::Unknown,
            http_status: 400,
            message: "secret access token".into(),
            details: None,
        });
        assert!(!friendly(&e).to_string().contains("secret"));
    }
    #[test]
    fn refused_sign_ins_never_echo_server_text() {
        let api = |code, message: &str| proton_sdk::error::ProtonApiError {
            code,
            http_status: 422,
            message: message.into(),
            details: None,
        };
        let e = LoginError::Rejected(api(ResponseCode::Unknown, "secret server text"));
        assert!(!refused(&e).to_string().contains("secret"));
        let blocked = LoginError::Blocked(api(ResponseCode::Blocked, "secret"));
        assert!(refused(&blocked).to_string().contains("blocked"));
    }
    #[tokio::test]
    async fn cancelling_verification_drops_its_credentials_and_rejects_late_tokens() {
        let auth = service(Arc::new(Vault::default()));
        auth.state.lock().await.verification =
            Some(("user".into(), Zeroizing::new(b"password".to_vec())));
        auth.publish(
            Stage::Verification,
            "user".into(),
            Some("https://verify.proton.me/".into()),
        );
        let old = auth.cancel.read().unwrap().clone();
        auth.reset(false).await.unwrap();
        assert!(old.is_cancelled());
        assert!(auth.state.lock().await.verification.is_none());
        assert!(
            auth.begin(String::new(), vec![], Some("late token".into()))
                .await
                .is_err()
        );
        assert_eq!(auth.status().stage, Stage::SignedOut);
    }
    #[tokio::test]
    async fn failed_keyring_deletion_still_invalidates_old_refresh_writers() {
        let vault = Arc::new(Vault::default());
        let bytes = saved().encode().unwrap();
        let (auth, keeper) = restored(&vault).await;
        let old = auth.account().await.unwrap();
        vault.fail_clear.store(true, Ordering::Relaxed);
        assert!(auth.reset(true).await.is_err());
        assert!(old.cancel.is_cancelled());
        assert_eq!(auth.status().stage, Stage::SignedOut);
        keeper.renewed(tokens());
        assert_eq!(vault.load().unwrap().unwrap().as_slice(), bytes.as_slice());
        vault.fail_clear.store(false, Ordering::Relaxed);
        auth.reset(true).await.unwrap();
        assert!(vault.load().unwrap().is_none());
    }
}
