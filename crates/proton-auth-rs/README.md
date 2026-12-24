# proton-auth-rs

Credential storage for the Proton Drive app family (proton-drive-linux,
Proton Gallery, Proton Stream).

- `SecretStore`: the one interface a signed-in session and other secrets are
  kept behind. Android and iOS apps implement it over their platform keystore.
- `KeyringStore` (feature `keyring`): the OS credential store. Secret Service
  on Linux and the BSDs, Credential Manager on Windows, the login Keychain on
  macOS. It reads entries written by `keyring` 3, so moving an app over keeps
  its users signed in.
  - It reconnects once when the Secret Service fails the process's connection,
    for example after the provider restarted.
  - On the Secret Service, a changed secret is written as a new item that
    replaces the old one, because oo7 before 0.7.0 keeps an edited secret only
    in memory.
  On Linux this links libdbus: building needs `libdbus-1-dev` (Debian/Ubuntu)
  or `dbus-devel` (Fedora) and `pkg-config`.
- `session` (feature `session`): the sign-in sequence over proton-sdk:
  password (restarted with a solved CAPTCHA), second-factor code, mailbox
  password, then key passphrases and salts. Security-key-only accounts, blocked
  sign-ins and refused passwords come back as their own errors. Each app keeps
  its own stored format; `SessionTokens` is the common part, with the resume
  conversion.
- `StoredSession` and `StoredPassphrases` (feature `session`): the layout the
  apps save a session in, with the conversions from and to proton-sdk. An app
  that saves more embeds them with `#[serde(flatten)]`.
- `SessionKeeper` (feature `session`): saves every token renewal into the stored
  session, tries again when the store refuses, and leaves a newer sign-in alone.
- `device_auth` (feature `device-auth`): asks for the user's password through
  polkit on Linux, or for Windows Hello. On Linux the app installs a polkit
  policy with its action.
- `browser_captcha` (feature `browser-captcha`): Proton's CAPTCHA in the user's
  browser, for desktop apps without a web view.
- `Chunked`: splits a value too long for one entry (Windows caps an entry at
  1280 UTF-16 units) across several.
- `MemoryStore`: secrets for this process only.

```rust
use proton_auth_rs::{Chunked, KeyringStore, SecretStore};

let secrets = Chunked::new(KeyringStore::new("my-app"));
secrets.set("session", "{...}")?;
assert!(secrets.get("session")?.is_some());
# Ok::<(), proton_auth_rs::Error>(())
```

License: MIT
