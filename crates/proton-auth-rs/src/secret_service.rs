//! Saving a new secret into an existing Secret Service item by replacing the
//! item, not by editing its secret (proton-drive-linux B291).
//!
//! oo7-daemon before 0.7.0 applies `SetSecret` only in memory: the keyring
//! file keeps the old secret, and it comes back once the daemon restarts.
//! Fedora 45 ships such a build (`0.7.0~beta^1.e91b98a`). Every refreshed
//! sign-in proton-drive-linux saved there was gone after a reboot, and the next start found
//! a refresh token Proton had already spent.
//!
//! `CreateItem` with `replace` is written to the file there, and every
//! provider implements it. So a secret that changes is written as a new item
//! that replaces the old one: in the old one's collection, with its label and
//! all of its attributes, so the provider recognises it as the same entry.

use dbus::Message;
use dbus::arg::{RefArg, Variant};
use dbus::blocking::Connection;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::message::MatchRule;
use dbus_secret_service::{Collection, EncryptionType, Path, SecretService};
use std::collections::HashMap;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

/// The content type the keyring store writes its secrets with.
const CONTENT_TYPE: &str = "application/octet-stream";

const DEST: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const PROMPT: &str = "org.freedesktop.Secret.Prompt";
/// The path the Secret Service answers for "no object", such as no prompt.
const NO_OBJECT: &str = "/";
/// How long one call to the Secret Service may take. Generous, so that a busy
/// keyring answers before the call is given up: see [`unlock_within`].
const CALL_TIMEOUT: Duration = Duration::from_secs(25);

/// What [`replace`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Replaced {
    /// The secret is saved.
    Saved,
    /// Nothing was changed; save it the usual way. Says why, for the log.
    Skipped(String),
}

/// Save `secret` into the one item for `service`/`user` by replacing it.
///
/// Skips, changing nothing, when there is no such item yet (the store creates
/// it), when there is more than one, when it is locked, or when the Secret
/// Service fails before the new item exists. Never shows a prompt: one would
/// block the caller, so it is dismissed and the write is skipped.
pub(crate) fn replace(service: &str, user: &str, secret: &[u8]) -> Replaced {
    match try_replace(service, user, secret) {
        Ok(replaced) => replaced,
        Err(e) => Replaced::Skipped(e.to_string()),
    }
}

fn try_replace(
    service: &str,
    user: &str,
    secret: &[u8],
) -> Result<Replaced, dbus_secret_service::Error> {
    let ss = SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 0)?;
    let lookup = HashMap::from([("service", service), ("username", user)]);
    let found = ss.search_items(lookup.clone())?;
    if !found.locked.is_empty() {
        return Ok(Replaced::Skipped("the item is locked".into()));
    }
    let [old] = found.unlocked.as_slice() else {
        return Ok(Replaced::Skipped(format!(
            "{} items match, not one",
            found.unlocked.len()
        )));
    };
    let Some(collection) = collection_of(&old.path) else {
        return Ok(Replaced::Skipped(format!(
            "no collection in the item path {}",
            old.path
        )));
    };
    let label = old.get_label()?;
    let attributes = old.get_attributes()?;
    let attributes: HashMap<&str, &str> = attributes
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let collection = Collection::new(&ss, collection);
    let new = collection.create_item(&label, attributes, secret, true, CONTENT_TYPE)?;

    // A provider that did not match the old item leaves it next to the new
    // one, and two items make every read ambiguous.
    let after = ss.search_items(lookup)?;
    for item in after.unlocked.iter().chain(&after.locked) {
        if item.path == new.path {
            continue;
        }
        if let Err(e) = item.delete() {
            // The old item still holds the previous secret, so taking the new
            // one out leaves things as they were, for the usual write.
            if let Err(undo) = new.delete() {
                tracing::error!(
                    error = %undo,
                    service,
                    "could not remove a duplicate keyring item; remove one of the two \
                     entries for this service in your keyring and sign in again"
                );
            }
            return Ok(Replaced::Skipped(format!(
                "could not remove the replaced item: {e}"
            )));
        }
    }
    Ok(Replaced::Saved)
}

/// Unlock what a store call for `service`/`user` needs, waiting at most
/// `timeout` for the user to answer the unlock prompt.
///
/// The store unlocks a locked item or collection itself, but its prompt waits
/// for an answer for as long as the process runs. A daemon that reads or saves
/// its session while the keyring is locked then hangs, at start or on its way
/// out. Unlocked here first, on a connection whose
/// prompt gives up, the store finds nothing left to prompt for.
///
/// Unlocks the matching items, or, when there are none yet, the default
/// collection the store would create one in. `Err(Error::Prompt)` means the
/// prompt was dismissed or not answered in time, and the keyring is still
/// locked.
///
/// Opens no Secret Service session: searching, reading the default alias and
/// unlocking need none. gnome-keyring aborts when a client leaves before its
/// `OpenSession` is answered, and restarts with every keyring locked, so the
/// user is asked for the password again. A session opened here on every
/// keyring call, by many short `pdfs` commands, made that crash likely under
/// load (proton-drive-linux B348).
pub(crate) fn unlock_within(
    service: &str,
    user: &str,
    timeout: Duration,
) -> Result<(), dbus_secret_service::Error> {
    let connection = Connection::new_session()?;
    let secrets = connection.with_proxy(DEST, SERVICE_PATH, CALL_TIMEOUT);
    let lookup = HashMap::from([("service", service), ("username", user)]);
    let (unlocked, locked): (Vec<Path<'static>>, Vec<Path<'static>>) =
        secrets.method_call(SERVICE, "SearchItems", (lookup,))?;
    let targets = if !locked.is_empty() {
        locked
    } else if unlocked.is_empty() {
        // No default collection is the store's to report, not ours.
        let Ok((default,)) =
            secrets.method_call::<(Path<'static>,), _, _, _>(SERVICE, "ReadAlias", ("default",))
        else {
            return Ok(());
        };
        if &*default == NO_OBJECT {
            return Ok(());
        }
        let collection = connection.with_proxy(DEST, &default, CALL_TIMEOUT);
        if !collection.get::<bool>(COLLECTION, "Locked")? {
            return Ok(());
        }
        vec![default]
    } else {
        return Ok(());
    };
    let (_, prompt): (Vec<Path<'static>>, Path<'static>) =
        secrets.method_call(SERVICE, "Unlock", (targets,))?;
    if &*prompt == NO_OBJECT {
        return Ok(());
    }
    answer_prompt(&connection, prompt, timeout)
}

/// Show `prompt` and wait at most `timeout` for the user to answer it.
///
/// A prompt not answered in time is left open: answered later, it still
/// unlocks the keyring for the next call.
fn answer_prompt(
    connection: &Connection,
    prompt: Path<'static>,
    timeout: Duration,
) -> Result<(), dbus_secret_service::Error> {
    if timeout.is_zero() {
        return Err(dbus_secret_service::Error::Prompt);
    }
    let (tx, rx) = mpsc::channel();
    let rule = MatchRule::new_signal(PROMPT, "Completed").with_path(prompt.clone());
    let token = connection.add_match(
        rule,
        move |(dismissed, _): (bool, Variant<Box<dyn RefArg>>), _: &Connection, _: &Message| {
            let _ = tx.send(dismissed);
            false
        },
    )?;
    let shown = connection
        .with_proxy(DEST, &prompt, CALL_TIMEOUT)
        .method_call::<(), _, _, _>(PROMPT, "Prompt", ("",));
    let answer = shown.map_err(Into::into).and_then(|()| {
        let deadline = Instant::now() + timeout;
        loop {
            match rx.try_recv() {
                Ok(false) => return Ok(()),
                Ok(true) | Err(TryRecvError::Disconnected) => {
                    return Err(dbus_secret_service::Error::Prompt);
                }
                Err(TryRecvError::Empty) => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(dbus_secret_service::Error::Prompt);
            }
            connection.process(left.min(Duration::from_secs(1)))?;
        }
    });
    let _ = connection.remove_match(token);
    answer
}

/// The collection an item path belongs to: the path without its last part,
/// as long as it is a Secret Service object path.
fn collection_of(item: &Path<'_>) -> Option<Path<'static>> {
    let (collection, _) = item.rsplit_once('/')?;
    if !collection.starts_with("/org/freedesktop/secrets/") || collection.ends_with('/') {
        return None;
    }
    Path::new(collection.to_owned()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collection(item: &str) -> Option<String> {
        collection_of(&Path::new(item).unwrap()).map(|p| p.to_string())
    }

    #[test]
    fn an_item_belongs_to_the_collection_its_path_names() {
        assert_eq!(
            collection("/org/freedesktop/secrets/collection/login/14").as_deref(),
            Some("/org/freedesktop/secrets/collection/login")
        );
        assert_eq!(
            collection("/org/freedesktop/secrets/aliases/default/3").as_deref(),
            Some("/org/freedesktop/secrets/aliases/default")
        );
    }

    /// Run against a throwaway Secret Service only, for example in
    /// `dbus-run-session` with its own gnome-keyring:
    /// `cargo test -p proton-auth-rs --features keyring -- --ignored unlock_on_a_live`.
    #[test]
    #[ignore = "needs a Secret Service on the session bus"]
    fn unlock_on_a_live_secret_service() {
        let started = Instant::now();
        let answer = unlock_within("proton-auth-rs-test", "nobody", Duration::from_secs(2));
        eprintln!("unlock_within: {answer:?} after {:?}", started.elapsed());
        assert!(matches!(
            answer,
            Ok(()) | Err(dbus_secret_service::Error::Prompt)
        ));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_path_outside_the_secret_service_names_no_collection() {
        assert_eq!(collection("/org/example/item/1"), None);
        assert_eq!(collection("/item"), None);
    }
}
