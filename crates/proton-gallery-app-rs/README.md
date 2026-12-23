# proton-gallery-app-rs

The services of a Proton photo gallery app, shared by the desktop, mobile and
command-line apps and by apps that embed a gallery. The user interface and the
platform's credential store stay in the app.

```rust,no_run
use proton_gallery_app_rs::{App, client_configuration};
use proton_gallery_drive_rs::auth::CredentialVault;
use std::sync::Arc;

# async fn example(vault: Arc<dyn CredentialVault>) -> proton_gallery_app_rs::Result<()> {
let app = App::open("/path/to/data", vault, client_configuration("1.2.3")).await?;
app.restore_session().await?;
app.sync_photos_batch(false, |progress| println!("{} photos", progress.indexed)).await?;
# Ok(())
# }
```

- One `App` per data directory. An app that already owns a session opens it
  with `App::open_embedded`.
- Every `Error` is written for the user. `Error::Remote` and `Error::Local`
  keep their cause as `source()`; `Error::SessionExpired` means only signing
  in again helps; `Cancelled` and `Stale` are not failures to show.
- Take a `Generation` before work that outlives a request, and check it with
  `App::ensure_current` before showing the result: signing out starts a new one.

Part of [proton-rs](https://github.com/narrrl/proton-rs). MIT licensed.
