use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use keyring_core::{CredentialStore, Entry};
use zeroize::Zeroizing;

use crate::{Result, SecretStore};

/// Opens a connection to a credential store.
pub type Connector = Arc<dyn Fn() -> keyring_core::Result<Arc<CredentialStore>> + Send + Sync>;

/// Unlocks what a call for the given service and user needs, before the store
/// is asked, within a bounded wait for the user.
type Unlocker = Arc<dyn Fn(&str, &str) -> keyring_core::Result<()> + Send + Sync>;

/// How much longer than the prompt timeout a whole call may take: connecting,
/// opening the session, and the call itself.
const CALL_GRACE: Duration = Duration::from_secs(15);

/// The OS credential store: Secret Service on Linux and the BSDs, Credential
/// Manager on Windows, the login Keychain on macOS.
///
/// Every key is one entry of `service`, with the key as its user name. Those
/// are the entries `keyring` 3 wrote for the same service and user, on every
/// platform, so existing secrets still read.
///
/// The store holds one connection for the whole process. A Secret Service
/// session lives in the provider's memory: once the provider restarts (oo7's
/// unit restarts it on failure, and oo7 and gnome-keyring can both be
/// `--replace`d), every call on the old session fails for as long as the
/// process runs, and a daemon would keep refreshed tokens only in memory. A
/// platform failure therefore drops the connection and the call is made once
/// more on a new one. A locked keyring, a dismissed prompt or a missing entry
/// is not the connection's fault and comes back as it is.
///
/// On the Secret Service, a value that replaces an existing one is written as
/// a new item replacing the old item, never by editing the old item's secret:
/// oo7 before 0.7.0 keeps an edit only in memory, and after a reboot the old
/// secret is back (a spent refresh token, so the user is signed out).
pub struct KeyringStore {
    service: String,
    connect: Connector,
    store: Arc<Mutex<Option<Arc<CredentialStore>>>>,
    replace_items: fn() -> bool,
    /// Made by [`Self::new`]: the platform's store, not a connector's.
    platform: bool,
    unlock: Option<Unlocker>,
    /// How long a whole call may take before it fails as locked
    /// ([`Self::prompt_timeout`]).
    deadline: Option<Duration>,
}

impl std::fmt::Debug for KeyringStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyringStore")
            .field("service", &self.service)
            .field("replace_items", &(self.replace_items)())
            .field("bounded_unlock", &self.unlock.is_some())
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// What a call on another thread needs of the store: its parts, shared.
#[derive(Clone)]
struct Handle {
    service: String,
    connect: Connector,
    store: Arc<Mutex<Option<Arc<CredentialStore>>>>,
    /// Only the Secret Service replaces items.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd")),
        allow(dead_code)
    )]
    replace_items: fn() -> bool,
    unlock: Option<Unlocker>,
}

impl KeyringStore {
    /// The platform's credential store, entries under `service`.
    ///
    /// Connects on first use, not here, so a session bus that is not up yet
    /// is tried again on the next call.
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            connect: Arc::new(connect_platform),
            store: Arc::new(Mutex::new(None)),
            replace_items: || {
                cfg!(any(
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "openbsd"
                ))
            },
            platform: true,
            unlock: None,
            deadline: None,
        }
    }

    /// A store opened by `connect` instead of the platform's, for example
    /// `keyring_core::mock::Store` in tests. Items are edited in place.
    pub fn with_connector(service: impl Into<String>, connect: Connector) -> Self {
        Self {
            service: service.into(),
            connect,
            store: Arc::new(Mutex::new(None)),
            replace_items: || false,
            platform: false,
            unlock: None,
            deadline: None,
        }
    }

    /// Wait at most `timeout` for the user to unlock a locked keyring, then
    /// fail the call with [`keyring_core::Error::NoStorageAccess`].
    ///
    /// Without it, a call that finds the keyring locked shows the unlock
    /// prompt and waits for an answer for as long as the process runs: a
    /// daemon that saves its session on the way out never exits, and one that
    /// reads it at start never starts. A zero `timeout` never shows the
    /// prompt. Only the Secret Service prompts; elsewhere, and for a store
    /// from [`Self::with_connector`], this changes nothing.
    ///
    /// The locked keyring is unlocked first with that bounded prompt. The
    /// call itself also runs on its own thread and is given up after
    /// `timeout` and a grace of 15 s: a provider that restarts while it is
    /// asked can come back locked between the unlock and the call, and the
    /// store's own prompt, or a session bus that never answers, would wait
    /// without limit. A call given up drops the connection; its thread ends
    /// whenever the provider answers.
    pub fn prompt_timeout(mut self, timeout: Duration) -> Self {
        self.unlock = platform_unlocker(timeout).filter(|_| self.platform);
        self.deadline = self.unlock.as_ref().map(|_| timeout + CALL_GRACE);
        self
    }

    /// Decide per write whether a changed secret replaces the Secret Service
    /// item instead of editing it. [`Self::new`] always replaces on the
    /// Secret Service; [`Self::with_connector`] never does, since it talks to
    /// the store `connect` opens rather than to the Secret Service.
    pub fn replace_items(mut self, when: fn() -> bool) -> Self {
        self.replace_items = when;
        self
    }

    /// The service every entry is stored under.
    pub fn service(&self) -> &str {
        &self.service
    }

    /// Run `op` on the entry for `user`, reconnecting once if the store fails
    /// the call, within the deadline [`Self::prompt_timeout`] sets.
    ///
    /// For callers that need more than [`SecretStore`] offers, such as raw
    /// secrets or the exact `keyring_core::Error`.
    pub fn with_entry<T: Send + 'static>(
        &self,
        user: &str,
        op: impl Fn(&Entry) -> keyring_core::Result<T> + Send + 'static,
    ) -> keyring_core::Result<T> {
        let user = user.to_owned();
        self.bounded(move |handle| handle.with_entry(&user, &op))
    }

    /// [`Self::prompt_timeout`] with `unlock` in place of the Secret Service,
    /// and `deadline` for the whole call.
    #[cfg(test)]
    fn with_unlocker(mut self, unlock: Unlocker, deadline: Option<Duration>) -> Self {
        self.unlock = Some(unlock);
        self.deadline = deadline;
        self
    }

    /// Drop the connection, so the next call connects again.
    pub fn disconnect(&self) {
        *slot(&self.store) = None;
    }

    fn handle(&self) -> Handle {
        Handle {
            service: self.service.clone(),
            connect: Arc::clone(&self.connect),
            store: Arc::clone(&self.store),
            replace_items: self.replace_items,
            unlock: self.unlock.clone(),
        }
    }

    /// Run `call`, on its own thread and given up after the deadline if there
    /// is one. A call given up fails as locked: the keyring did not answer, so
    /// what it holds is out of reach, as with a prompt nobody answered.
    fn bounded<T: Send + 'static>(
        &self,
        call: impl FnOnce(&Handle) -> keyring_core::Result<T> + Send + 'static,
    ) -> keyring_core::Result<T> {
        let handle = self.handle();
        let Some(limit) = self.deadline else {
            return call(&handle);
        };
        let (tx, rx) = sync_channel(1);
        std::thread::Builder::new()
            .name("keyring-call".into())
            .spawn(move || {
                let _ = tx.send(call(&handle));
            })
            .map_err(|e| keyring_core::Error::PlatformFailure(e.into()))?;
        match rx.recv_timeout(limit) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                tracing::warn!(
                    service = %self.service,
                    ?limit,
                    "the keyring did not answer in time; giving up on the call"
                );
                self.disconnect();
                Err(keyring_core::Error::NoStorageAccess(
                    format!("the keyring did not answer within {limit:?}").into(),
                ))
            }
            Err(RecvTimeoutError::Disconnected) => Err(keyring_core::Error::PlatformFailure(
                "the keyring call ended without an answer".into(),
            )),
        }
    }

    /// Save raw bytes under `key`, for a secret that is not text.
    ///
    /// Bytes and text are stored differently on Windows (text as UTF-16), so
    /// read a value back the way it was written: [`Self::get_bytes`] here,
    /// [`SecretStore::get`] for [`SecretStore::set`].
    pub fn set_bytes(&self, key: &str, value: &[u8]) -> Result<()> {
        let (key, value) = (key.to_owned(), Zeroizing::new(value.to_vec()));
        Ok(self.bounded(move |handle| {
            if handle.replace(&key, &value) {
                return Ok(());
            }
            handle.with_entry(&key, &|entry: &Entry| entry.set_secret(&value))
        })?)
    }

    /// The raw bytes saved under `key` by [`Self::set_bytes`], if any.
    pub fn get_bytes(&self, key: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        match self.with_entry(key, |entry| entry.get_secret()) {
            Ok(value) => Ok(Some(Zeroizing::new(value))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

impl Handle {
    fn with_entry<T>(
        &self,
        user: &str,
        op: &impl Fn(&Entry) -> keyring_core::Result<T>,
    ) -> keyring_core::Result<T> {
        self.unlock_for(user)?;
        let store = self.store()?;
        match op(&store.build(&self.service, user, None)?) {
            Err(keyring_core::Error::PlatformFailure(e)) => {
                tracing::warn!(
                    error = %e,
                    service = %self.service,
                    "the credential store failed this process's connection; reconnecting"
                );
                self.drop_store(&store);
                // A provider that restarted comes back locked.
                self.unlock_for(user)?;
                let store = self.store()?;
                op(&store.build(&self.service, user, None)?)
            }
            result => result,
        }
    }

    /// Unlock what a call for `user` needs, if [`KeyringStore::prompt_timeout`]
    /// was set. Only a prompt that was not answered fails the call: anything
    /// else is the store's to find and report, within the call's deadline.
    fn unlock_for(&self, user: &str) -> keyring_core::Result<()> {
        let Some(unlock) = &self.unlock else {
            return Ok(());
        };
        match unlock(&self.service, user) {
            Err(keyring_core::Error::NoStorageAccess(e)) => {
                tracing::warn!(
                    error = %e,
                    service = %self.service,
                    "the keyring is locked and was not unlocked in time"
                );
                Err(keyring_core::Error::NoStorageAccess(e))
            }
            Err(e) => {
                tracing::debug!(error = %e, service = %self.service, "unlocking the keyring first failed");
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    /// The connected store, connecting now if there is none.
    ///
    /// Threads failing at the same time drop the broken store once and share
    /// its replacement.
    fn store(&self) -> keyring_core::Result<Arc<CredentialStore>> {
        let mut slot = slot(&self.store);
        if let Some(store) = slot.as_ref() {
            return Ok(Arc::clone(store));
        }
        let store = (self.connect)()?;
        *slot = Some(Arc::clone(&store));
        Ok(store)
    }

    /// Forget `failed`, unless another thread has already replaced it.
    fn drop_store(&self, failed: &Arc<CredentialStore>) {
        let mut slot = slot(&self.store);
        if slot
            .as_ref()
            .is_some_and(|store| Arc::ptr_eq(store, failed))
        {
            *slot = None;
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
    fn replace(&self, key: &str, value: &[u8]) -> bool {
        if !(self.replace_items)() {
            return false;
        }
        match crate::secret_service::replace(&self.service, key, value) {
            crate::secret_service::Replaced::Saved => true,
            crate::secret_service::Replaced::Skipped(why) => {
                tracing::debug!(%why, "not replacing the keyring item; writing it in place");
                false
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd")))]
    fn replace(&self, _key: &str, _value: &[u8]) -> bool {
        false
    }
}

fn slot(
    store: &Mutex<Option<Arc<CredentialStore>>>,
) -> std::sync::MutexGuard<'_, Option<Arc<CredentialStore>>> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl SecretStore for KeyringStore {
    fn set(&self, key: &str, value: &str) -> Result<()> {
        let (key, value) = (key.to_owned(), Zeroizing::new(value.to_owned()));
        Ok(self.bounded(move |handle| {
            if handle.replace(&key, value.as_bytes()) {
                return Ok(());
            }
            handle.with_entry(&key, &|entry: &Entry| entry.set_password(&value))
        })?)
    }

    fn get(&self, key: &str) -> Result<Option<String>> {
        match self.with_entry(key, |entry| entry.get_password()) {
            Ok(value) => Ok(Some(value)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn delete(&self, key: &str) -> Result<()> {
        match self.with_entry(key, |entry| entry.delete_credential()) {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
fn platform_unlocker(timeout: std::time::Duration) -> Option<Unlocker> {
    Some(Arc::new(move |service: &str, user: &str| {
        crate::secret_service::unlock_within(service, user, timeout).map_err(|e| match e {
            dbus_secret_service::Error::Prompt => keyring_core::Error::NoStorageAccess(
                format!("the unlock prompt was dismissed or not answered within {timeout:?}")
                    .into(),
            ),
            e => keyring_core::Error::PlatformFailure(e.into()),
        })
    }))
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd")))]
fn platform_unlocker(_timeout: std::time::Duration) -> Option<Unlocker> {
    None
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
fn connect_platform() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(dbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(target_os = "windows")]
fn connect_platform() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn connect_platform() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "windows",
    target_os = "macos"
)))]
fn connect_platform() -> keyring_core::Result<Arc<CredentialStore>> {
    Err(keyring_core::Error::NotSupportedByStore(
        "no OS credential store on this platform".into(),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct Fixture {
        keyring: KeyringStore,
        connects: Arc<AtomicUsize>,
        backing: Arc<CredentialStore>,
    }

    /// A keyring over one mock store that survives reconnects, counting them.
    fn fixture() -> Fixture {
        let backing: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let connects = Arc::new(AtomicUsize::new(0));
        let keyring = KeyringStore::with_connector("proton-auth-rs-test", {
            let backing = Arc::clone(&backing);
            let connects = Arc::clone(&connects);
            Arc::new(move || {
                connects.fetch_add(1, Ordering::SeqCst);
                Ok(Arc::clone(&backing))
            })
        });
        Fixture {
            keyring,
            connects,
            backing,
        }
    }

    /// Make the next call on `user`'s mock entry fail with `error`.
    fn fail_next(fixture: &Fixture, user: &str, error: keyring_core::Error) {
        let entry = fixture
            .backing
            .build("proton-auth-rs-test", user, None)
            .unwrap();
        entry
            .as_any()
            .downcast_ref::<keyring_core::mock::Cred>()
            .unwrap()
            .set_error(error);
    }

    fn platform_failure() -> keyring_core::Error {
        keyring_core::Error::PlatformFailure("org.freedesktop.Secret.Error.NoSession".into())
    }

    #[test]
    fn a_saved_secret_reads_back_until_deleted() {
        let f = fixture();
        assert_eq!(f.keyring.get("session").unwrap(), None);
        f.keyring.set("session", "tokens").unwrap();
        assert_eq!(f.keyring.get("session").unwrap().as_deref(), Some("tokens"));
        f.keyring.delete("session").unwrap();
        f.keyring.delete("session").unwrap();
        assert_eq!(f.keyring.get("session").unwrap(), None);
    }

    #[test]
    fn raw_bytes_read_back_as_written() {
        let f = fixture();
        assert_eq!(f.keyring.get_bytes("vault").unwrap(), None);
        f.keyring.set_bytes("vault", &[0, 159, 146, 150]).unwrap();
        assert_eq!(
            f.keyring
                .get_bytes("vault")
                .unwrap()
                .as_deref()
                .map(|v| v.as_slice()),
            Some(&[0u8, 159, 146, 150][..])
        );
        f.keyring.delete("vault").unwrap();
        assert_eq!(f.keyring.get_bytes("vault").unwrap(), None);
    }

    #[test]
    fn connects_once_and_reuses_the_connection() {
        let f = fixture();
        f.keyring.set("a", "1").unwrap();
        f.keyring.get("a").unwrap();
        f.keyring.delete("a").unwrap();
        assert_eq!(f.connects.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_platform_failure_reconnects_and_retries_once() {
        let f = fixture();
        f.keyring.set("session", "tokens").unwrap();
        fail_next(&f, "session", platform_failure());
        assert_eq!(f.keyring.get("session").unwrap().as_deref(), Some("tokens"));
        assert_eq!(f.connects.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_locked_store_is_reported_without_reconnecting() {
        let f = fixture();
        f.keyring.set("session", "tokens").unwrap();
        fail_next(
            &f,
            "session",
            keyring_core::Error::NoStorageAccess("locked".into()),
        );
        assert!(matches!(
            f.keyring.get("session"),
            Err(crate::Error::Keyring(keyring_core::Error::NoStorageAccess(
                _
            )))
        ));
        assert_eq!(f.connects.load(Ordering::SeqCst), 1);
    }

    /// An unlocker that answers with `answer` and counts its calls.
    fn unlocker(answer: fn() -> keyring_core::Result<()>) -> (Unlocker, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let unlock: Unlocker = Arc::new(move |_: &str, _: &str| {
            counted.fetch_add(1, Ordering::SeqCst);
            answer()
        });
        (unlock, calls)
    }

    #[test]
    fn a_keyring_not_unlocked_in_time_fails_the_call_without_asking_the_store() {
        let (unlock, calls) =
            unlocker(|| Err(keyring_core::Error::NoStorageAccess("not answered".into())));
        let f = fixture();
        let keyring = f.keyring.with_unlocker(unlock, None);
        assert!(matches!(
            keyring.get("session"),
            Err(crate::Error::Keyring(keyring_core::Error::NoStorageAccess(
                _
            )))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(f.connects.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_unlock_that_fails_otherwise_leaves_the_call_to_the_store() {
        let (unlock, _) = unlocker(|| Err(platform_failure()));
        let f = fixture();
        let keyring = f.keyring.with_unlocker(unlock, None);
        keyring.set("session", "tokens").unwrap();
        assert_eq!(keyring.get("session").unwrap().as_deref(), Some("tokens"));
    }

    #[test]
    fn a_reconnect_unlocks_again_before_the_call_is_made_once_more() {
        let (unlock, calls) = unlocker(|| Ok(()));
        let f = fixture();
        f.keyring.set("session", "tokens").unwrap();
        fail_next(&f, "session", platform_failure());
        let connects = Arc::clone(&f.connects);
        let keyring = f.keyring.with_unlocker(unlock, None);
        assert_eq!(keyring.get("session").unwrap().as_deref(), Some("tokens"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(connects.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_prompt_timeout_leaves_a_connector_store_alone() {
        let f = fixture();
        let keyring = f.keyring.prompt_timeout(std::time::Duration::ZERO);
        assert!(keyring.unlock.is_none());
        assert!(keyring.deadline.is_none());
        keyring.set("session", "tokens").unwrap();
    }

    /// A provider that restarts while it is asked can leave a call waiting on
    /// a prompt or a bus that never answers. The call fails as locked once the
    /// deadline passes, and drops the connection.
    #[test]
    fn a_call_the_keyring_does_not_answer_in_time_fails_as_locked() {
        let unlock: Unlocker = Arc::new(|_: &str, _: &str| {
            std::thread::sleep(std::time::Duration::from_secs(3));
            Ok(())
        });
        let f = fixture();
        f.keyring.set("session", "tokens").unwrap();
        let keyring = f
            .keyring
            .with_unlocker(unlock, Some(std::time::Duration::from_millis(200)));
        let started = std::time::Instant::now();
        assert!(matches!(
            keyring.get("session"),
            Err(crate::Error::Keyring(keyring_core::Error::NoStorageAccess(
                _
            )))
        ));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(slot(&keyring.store).is_none(), "the connection is dropped");
    }

    #[test]
    fn a_call_answered_in_time_goes_through() {
        let (unlock, calls) = unlocker(|| Ok(()));
        let f = fixture();
        let keyring = f
            .keyring
            .with_unlocker(unlock, Some(std::time::Duration::from_secs(10)));
        keyring.set("session", "tokens").unwrap();
        keyring.set_bytes("vault", &[1, 2, 3]).unwrap();
        assert_eq!(keyring.get("session").unwrap().as_deref(), Some("tokens"));
        assert_eq!(
            keyring
                .get_bytes("vault")
                .unwrap()
                .as_deref()
                .map(Vec::as_slice),
            Some(&[1u8, 2, 3][..])
        );
        keyring.delete("session").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn a_failed_connect_is_tried_again_on_the_next_call() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let backing: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let keyring = KeyringStore::with_connector("proton-auth-rs-test", {
            let attempts = Arc::clone(&attempts);
            Arc::new(move || {
                if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(keyring_core::Error::NoStorageAccess(
                        "no session bus".into(),
                    ))
                } else {
                    Ok(Arc::clone(&backing))
                }
            })
        });
        assert!(keyring.get("session").is_err());
        assert_eq!(keyring.get("session").unwrap(), None);
    }
}
