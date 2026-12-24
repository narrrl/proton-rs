use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use proton_sdk::http::Tokens;
use proton_sdk::session::ProtonApiSession;
use serde_json::Value;
use zeroize::{Zeroize as _, Zeroizing};

use crate::{Error, Result, SecretStore};

/// How long to wait before each new try at a save the store refused; the last
/// delay repeats. A locked or restarting keyring usually comes back within
/// seconds, and one that does not must not be asked in a tight loop.
const RETRY: &[Duration] = &[
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(300),
];

/// Keeps a saved session usable while Proton renews its tokens.
///
/// Refresh tokens work once. After a renewal the saved one is spent, so the
/// new one has to reach the store, or the next start needs a new sign-in. A
/// save the store refuses is therefore tried again until it succeeds.
///
/// A renewal is only written into the session it belongs to: the saved one has
/// to have the same session ID and still hold the refresh token this keeper
/// last left there. Anything else is a newer sign-in, or another process that
/// renewed first, and writing would put a spent token over a live one. A
/// missing session is never made again, and counts as a refusal, because some
/// keyrings report a locked entry as absent.
///
/// The saved text is a JSON object with the fields of
/// [`StoredSession`](crate::StoredSession). Its other fields stay as they are.
///
/// Dropping the keeper does not stop it. Call [`retire`](Self::retire) before
/// the saved session is deleted or replaced by a new sign-in, so that a save
/// under way cannot bring the old one back.
#[derive(Clone)]
pub struct SessionKeeper(Arc<Inner>);

struct Inner {
    store: Box<dyn SecretStore>,
    key: String,
    session_id: String,
    retry: &'static [Duration],
    state: Mutex<State>,
    /// Wakes the retrying thread when the keeper retires.
    changed: Condvar,
}

struct State {
    /// The refresh token the store holds for this session, as far as known.
    saved_refresh: Zeroizing<String>,
    /// The latest renewal, until the store has taken it.
    unsaved: Option<Unsaved>,
    /// Whether a thread is retrying.
    retrying: bool,
    retired: bool,
}

struct Unsaved(Tokens);

impl Drop for Unsaved {
    fn drop(&mut self) {
        self.0.access_token.zeroize();
        self.0.refresh_token.zeroize();
    }
}

impl SessionKeeper {
    /// Save every renewal of `session` into the session under `key`.
    ///
    /// Call it once the session is in `store`. `saved_refresh` is the refresh
    /// token it was saved with. This replaces the session's
    /// `set_on_tokens_refreshed` callback.
    pub fn attach(
        session: &ProtonApiSession,
        store: impl SecretStore + 'static,
        key: impl Into<String>,
        saved_refresh: impl Into<String>,
    ) -> Self {
        let keeper = Self::new(
            session.session_id().as_str(),
            store,
            key,
            saved_refresh,
            RETRY,
        );
        // Holds no session, so the callback makes no cycle.
        let handler = keeper.clone();
        session
            .http()
            .set_on_tokens_refreshed(move |tokens| handler.renewed(tokens));
        keeper
    }

    fn new(
        session_id: &str,
        store: impl SecretStore + 'static,
        key: impl Into<String>,
        saved_refresh: impl Into<String>,
        retry: &'static [Duration],
    ) -> Self {
        Self(Arc::new(Inner {
            store: Box::new(store),
            key: key.into(),
            session_id: session_id.to_owned(),
            retry,
            state: Mutex::new(State {
                saved_refresh: Zeroizing::new(saved_refresh.into()),
                unsaved: None,
                retrying: false,
                retired: false,
            }),
            changed: Condvar::new(),
        }))
    }

    /// Whether renewed tokens are still waiting for the store. Until they are
    /// saved, ending the process means a new sign-in.
    pub fn is_unsaved(&self) -> bool {
        self.0.state().unsaved.is_some()
    }

    /// Try to save now what the store refused before, for example when the app
    /// is about to end. `Ok` when nothing is waiting.
    pub fn flush(&self) -> Result<()> {
        self.0.save(&mut self.0.state())
    }

    /// Stop saving, and drop what is not saved. When this returns no save is
    /// under way, and none follows, also not from a request still running.
    pub fn retire(&self) {
        let mut state = self.0.state();
        state.retired = true;
        state.unsaved = None;
        self.0.changed.notify_all();
    }

    /// Save a renewal. [`attach`](Self::attach) has the session call this.
    pub fn renewed(&self, tokens: Tokens) {
        let mut state = self.0.state();
        let tokens = Unsaved(tokens);
        if state.retired {
            return;
        }
        state.unsaved = Some(tokens);
        let Err(error) = self.0.save(&mut state) else {
            return;
        };
        tracing::warn!(%error, "the renewed session could not be saved; trying again");
        if state.retrying {
            return;
        }
        let inner = self.0.clone();
        let spawned = std::thread::Builder::new()
            .name("session-keeper".into())
            .spawn(move || inner.keep_trying());
        match spawned {
            Ok(_) => state.retrying = true,
            Err(error) => tracing::error!(%error, "could not start saving the session again"),
        }
    }
}

impl std::fmt::Debug for SessionKeeper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionKeeper").finish_non_exhaustive()
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep_trying(&self) {
        let mut delays = self.retry.iter();
        let mut delay = Duration::ZERO;
        let mut state = self.state();
        while state.unsaved.is_some() {
            delay = delays.next().copied().unwrap_or(delay);
            // Ends early only when the keeper retires.
            state = self
                .changed
                .wait_timeout_while(state, delay, |state| !state.retired)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            if let Err(error) = self.save(&mut state) {
                tracing::debug!(%error, "the renewed session still could not be saved");
            }
        }
        // Under the lock, so a renewal refused after this starts a new thread.
        state.retrying = false;
    }

    /// Put the waiting renewal into the saved session, if there is one.
    fn save(&self, state: &mut State) -> Result<()> {
        let Some(Unsaved(tokens)) = &state.unsaved else {
            return Ok(());
        };
        let text = self
            .store
            .get(&self.key)?
            .map(Zeroizing::new)
            .ok_or_else(|| Error::Store("the saved session is missing".into()))?;
        let mut saved = Saved(
            serde_json::from_str(&text)
                .map_err(|_| Error::Store("the saved session is unreadable".into()))?,
        );
        if saved.field("session_id") == Some(&self.session_id)
            && saved
                .field("refresh_token")
                .is_some_and(|held| held == *state.saved_refresh || held == tokens.refresh_token)
        {
            saved.set("access_token", &tokens.access_token);
            saved.set("refresh_token", &tokens.refresh_token);
            self.store
                .set(&self.key, &Zeroizing::new(saved.0.to_string()))?;
            state.saved_refresh = Zeroizing::new(tokens.refresh_token.clone());
        } else {
            tracing::info!("another sign-in has replaced the saved session; leaving it alone");
        }
        state.unsaved = None;
        Ok(())
    }
}

/// The saved session as JSON, cleared from memory on drop.
struct Saved(Value);

impl Saved {
    fn field(&self, name: &str) -> Option<&str> {
        self.0.get(name)?.as_str()
    }

    fn set(&mut self, name: &str, value: &str) {
        if let Some(mut old) = self.0.get_mut(name).map(Value::take) {
            wipe(&mut old);
        }
        self.0[name] = Value::from(value);
    }
}

impl Drop for Saved {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(value: &mut Value) {
    match value {
        Value::String(text) => text.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(wipe),
        Value::Object(fields) => fields.values_mut().for_each(wipe),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::MemoryStore;

    const SAVED: &str =
        r#"{"access_token":"a0","refresh_token":"r0","server":"nas","session_id":"s"}"#;
    const QUICK: &[Duration] = &[Duration::from_millis(5)];
    const NEVER: &[Duration] = &[Duration::from_secs(3600)];

    /// A store that refuses its next `refuse` writes.
    #[derive(Default)]
    struct Moody {
        memory: MemoryStore,
        refuse: Mutex<u32>,
    }

    impl SecretStore for Moody {
        fn set(&self, key: &str, value: &str) -> Result<()> {
            let mut refuse = self.refuse.lock().unwrap();
            if *refuse > 0 {
                *refuse -= 1;
                return Err(Error::Store("locked".into()));
            }
            self.memory.set(key, value)
        }
        fn get(&self, key: &str) -> Result<Option<String>> {
            self.memory.get(key)
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.memory.delete(key)
        }
    }

    fn keeper(refuse: u32, retry: &'static [Duration]) -> (Arc<Moody>, SessionKeeper) {
        let store = Arc::new(Moody::default());
        store.memory.set("k", SAVED).unwrap();
        *store.refuse.lock().unwrap() = refuse;
        let keeper = SessionKeeper::new("s", store.clone(), "k", "r0", retry);
        (store, keeper)
    }

    fn renewal(n: u32) -> Tokens {
        Tokens {
            access_token: format!("a{n}"),
            refresh_token: format!("r{n}"),
        }
    }

    fn saved(store: &Moody) -> String {
        store.get("k").unwrap().unwrap()
    }

    fn eventually(what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn renewals_are_saved_and_other_fields_stay() {
        let (store, keeper) = keeper(0, NEVER);
        keeper.renewed(renewal(1));
        keeper.renewed(renewal(2));
        assert_eq!(saved(&store), SAVED.replace("a0", "a2").replace("r0", "r2"));
        assert!(!keeper.is_unsaved());
    }

    #[test]
    fn a_refused_save_is_tried_again_until_it_succeeds() {
        let (store, keeper) = keeper(3, QUICK);
        keeper.renewed(renewal(1));
        eventually("the renewal is saved", || !keeper.is_unsaved());
        assert!(saved(&store).contains("r1"));
        // The thread has ended or is ending; a later refusal is retried too.
        *store.refuse.lock().unwrap() = 2;
        keeper.renewed(renewal(2));
        eventually("the next renewal is saved", || !keeper.is_unsaved());
        assert!(saved(&store).contains("r2"));
    }

    #[test]
    fn a_newer_renewal_replaces_one_that_waits() {
        let (store, keeper) = keeper(1, NEVER);
        keeper.renewed(renewal(1));
        assert!(keeper.is_unsaved());
        keeper.renewed(renewal(2));
        assert!(!keeper.is_unsaved());
        assert!(saved(&store).contains("r2"));
        keeper.retire();
    }

    #[test]
    fn flush_saves_what_waits() {
        let (store, keeper) = keeper(2, NEVER);
        keeper.renewed(renewal(1));
        assert!(keeper.flush().is_err());
        keeper.flush().unwrap();
        assert!(saved(&store).contains("r1"));
        keeper.retire();
    }

    #[test]
    fn a_newer_sign_in_is_left_alone() {
        let (store, keeper) = keeper(0, NEVER);
        for newer in [
            SAVED.replace(r#""s""#, r#""other""#),
            SAVED.replace("r0", "renewed elsewhere"),
        ] {
            store.memory.set("k", &newer).unwrap();
            keeper.renewed(renewal(1));
            assert_eq!(saved(&store), newer);
            assert!(!keeper.is_unsaved());
        }
    }

    #[test]
    fn a_missing_session_is_not_made_again() {
        let (store, keeper) = keeper(0, NEVER);
        store.delete("k").unwrap();
        keeper.renewed(renewal(1));
        assert_eq!(store.get("k").unwrap(), None);
        // It was hidden, not gone.
        assert!(keeper.is_unsaved());
        store.memory.set("k", SAVED).unwrap();
        keeper.flush().unwrap();
        assert!(saved(&store).contains("r1"));
        keeper.retire();
    }

    #[test]
    fn nothing_is_saved_after_signing_out() {
        let (store, keeper) = keeper(1, NEVER);
        keeper.renewed(renewal(1));
        keeper.retire();
        assert!(!keeper.is_unsaved());
        // The retrying thread ends at once instead of after its delay.
        eventually("the thread ends", || !keeper.0.state().retrying);
        keeper.renewed(renewal(2));
        assert_eq!(saved(&store), SAVED);
    }
}
