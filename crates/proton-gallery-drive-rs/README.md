# proton-gallery-drive-rs

Proton Drive and Proton Photos as media sources for
[`proton-gallery-rs`](https://crates.io/crates/proton-gallery-rs), and the
account they are read with.

- **`auth`**: single-account sign-in with second factor, mailbox password and
  human verification. Tokens and derived key passphrases go to a
  `CredentialVault` the app supplies; passwords are never stored.
- **`photos`**: the Photos volume as a source.
- **`galleries`**: a Drive folder tree as a gallery with nested albums.
- **`connector`**: the seam for servers other than Proton.

Tell Proton which app is calling. Pass the app's own version, not this crate's:

```rust
let configuration = proton_gallery_drive_rs::client_configuration("1.2.3");
```

Part of [proton-rs](https://github.com/narrrl/proton-rs). MIT licensed.
