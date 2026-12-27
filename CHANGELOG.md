# Changelog

All notable changes to this workspace are documented here. The format follows
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) and the crates
follow semantic versioning.

## Unreleased

## proton-sdk 0.20 - 2026-12-27

proton-gallery-app-rs 0.8.0, proton-gallery-drive-rs 0.8.0, proton-auth-rs 0.9.0,
proton-media-rs 0.9.0 and proton-drive-tree-rs 0.8.0. They need `proton-sdk` and
`proton-drive-rs` 0.20.

### Security

- **Content its author did not sign is refused.** proton-sdk 0.20 checks the author's
  signature before any content is handed out, also when only a part of a file is read. A
  photo or video that fails gives an error (`ProtonError::Integrity`), and so does one
  without a signature.

### Changed

- **Breaking:** proton-sdk 0.20, whose types are part of the interface of all of these.
- The first bytes of a file over 200 MB take longer, as its whole list of blocks is read
  first.

## proton-sdk 0.19 - 2026-12-25

proton-gallery-app-rs 0.7.0, proton-gallery-drive-rs 0.7.0, proton-gallery-rs
0.3.2, proton-auth-rs 0.8.0, proton-media-rs 0.8.0 and proton-drive-tree-rs 0.7.0.
They need `proton-sdk` and `proton-drive-rs` 0.19.

### Added

- **A poll says when a volume is closed to the account** (proton-drive-tree-rs).
  `changes::Poll::access_lost` is set when a share ended or the volume is gone.
  `gap` is set with it, so a caller that knows only `gap` keeps working, but it
  would read the tree again on every poll.
- **Photo sizes from the timeline's details** (proton-gallery-app-rs). Reading
  places now also remembers the width and height a photo's uploader stated, so the
  grid can give a photo its shape before its picture is loaded.

### Changed

- **Thumbnails a grid asks for together are fetched together**
  (proton-gallery-app-rs). `App::thumbnail` waits 8 ms for other tiles and asks for
  up to 60 pictures at once, so the details and addresses of a screen of photos take
  two requests instead of two per photo. Each tile still gets its own picture as soon
  as it is there, or its own error.
- **The timeline opens faster** (proton-gallery-rs). `Catalog::timeline_outline` and
  its filtered forms read Proton's photos and the phone's in the order of their index
  instead of sorting them all, and look for hidden albums only if there are any. A
  library of 12,000 photos took 490 ms, now 190 ms.
- **Breaking:** proton-sdk 0.19, whose types are part of the interface of all of these
  except proton-gallery-rs.
- **Breaking:** `changes::Poll` has a new public field, `access_lost`
  (proton-drive-tree-rs).

### Fixed

- **One closed volume no longer stops or repeats the gallery check**
  (proton-gallery-app-rs). The other volumes are still checked, and the closed one
  no longer asks for a full refresh each time.
- **Losing access to the Photos volume is reported** (proton-gallery-app-rs)
  instead of starting a full scan that cannot succeed. The library stays as it is.

## proton-gallery-rs 0.3.1 - 2026-12-24

### Added

- **Map markers that stay put while the map is dragged** (proton-gallery-rs).
  `markers::MarkerIndex` groups all photos once for every zoom level, instead of
  the ones on screen for every frame. A marker sits where photos were taken, falls
  apart only into its own photos, and says at which zoom it does.

## proton-auth-rs 0.7.2, proton-gallery-drive-rs 0.6.1 - 2026-12-24

### Added

- **Renewed tokens survive a keyring that refuses them** (proton-auth-rs, feature
  `session`). `SessionKeeper` saves every token renewal into the saved session and
  tries again until the store takes it. Refresh tokens work once, so until now a
  refused save meant a new sign-in at the next start. It leaves a newer sign-in
  alone, and writes nothing after `retire`.

### Fixed

- **The gallery saves a renewed session again when the vault refuses it**
  (proton-gallery-drive-rs). It showed `persistence_failed` and waited for the next
  renewal; now the flag clears as soon as a new try succeeds.

## proton-auth-rs 0.7.1 - 2026-12-23

### Added

- **One layout for a saved session** (proton-auth-rs, feature `session`).
  `StoredSession` and `StoredPassphrases` replace the copy each app has. They
  read and write the same fields, so nobody has to sign in again.
- **Asking for the user's password or Windows Hello** (proton-auth-rs, feature
  `device-auth`). `device_auth` holds the polkit check of
  proton-gallery-app-rs and the Windows Hello prompt of Proton Gallery.
  proton-gallery-app-rs keeps its own check until its next breaking version.
- **Proton's CAPTCHA in the browser** (proton-auth-rs, feature
  `browser-captcha`), from Proton Gallery, for any app name.

## proton-sdk 0.18 - 2026-12-23

proton-gallery-app-rs 0.6.0, proton-gallery-drive-rs 0.6.0, proton-gallery-rs
0.3.0, proton-auth-rs 0.7.0, proton-media-rs 0.7.0, proton-drive-tree-rs 0.6.0,
proton-map-rs 0.1.1 and proton-rs 0.5.0, on proton-sdk and proton-drive-rs 0.18.

### Fixed

- **An ended session is reported as one everywhere** (proton-gallery-app-rs).
  Only the Photos sync recognised a revoked session or a disabled account.
  Albums, sharing, favorites, thumbnails, Drive galleries and the settings sync
  told the user to check their connection. All of them now fail with
  `Error::SessionExpired`.
- **A dropped connection during a tree walk is retried**
  (proton-drive-tree-rs, through proton-drive-rs 0.18). An error shared between
  concurrent loads lost its kind, so the walk took it for a permanent one.
- **One panic no longer disables sign-in until restart**
  (proton-gallery-drive-rs). A lock held during a panic made every later
  account call panic too.
- **A fresh dependency resolution builds again** (proton-map-rs).
  owned_ttf_parser 0.25.3 does not compile with ab_glyph 0.2.32, so ab_glyph
  0.2.33 is now the minimum.
- **Proton sees the version of the app, not of this library**
  (proton-gallery-drive-rs).

### Changed

- **Breaking, proton-gallery-app-rs:** `Error` tells failures apart.
  `Remote` and `Local` carry their cause as `source()`, `Timeout` is a call
  that took too long, and `Message` is left for requests that can't be carried
  out. `Error` is no longer `PartialEq`. The sentences shown to users are the
  same.
- **Breaking, proton-gallery-rs:** `Error::Remote` has the fields `action` and
  `source`; build it with `Error::remote`.
- **Breaking, proton-gallery-app-rs and proton-gallery-drive-rs:** `App::open`,
  `App::open_with_connector` and `AuthService::new` take the app's SDK
  configuration, and `client_configuration` takes the app's version.
- **Breaking, proton-gallery-app-rs:** the locks and counters of `App` are
  private. `photos_indexed` and `drive_indexed` read progress; `index_photos`,
  `index_drive` and `check_backup` take the place of locking a field.
- **Breaking:** proton-auth-rs, proton-media-rs and proton-drive-tree-rs have
  proton-sdk types in their APIs and move to 0.18 with it.

### Deprecated

- **The umbrella crate `proton-rs`.** 0.5.0 is its last version. Depend on the
  crates it re-exports.

### Removed

- `App::open_hosted` and `AuthService::hosted`, deprecated since they were
  renamed to `open_embedded` and `embedded`; and
  `proton_gallery_drive_rs::APP_VERSION`.

## proton-auth-rs 0.6.1 - 2026-12-20

### Fixed

- **The keyring no longer opens a Secret Service session just to unlock.**
  Every keyring call first unlocked what it needs, on a new connection that
  opened a session. Searching and unlocking need no session. gnome-keyring
  aborts when a client leaves before its `OpenSession` is answered, and it
  restarts with every keyring locked, so the user sees the unlock prompt
  again. Many short-lived processes made that crash likely under load
  (proton-drive-linux B348). The unlock now uses only `SearchItems`,
  `ReadAlias`, `Unlock` and the prompt, and allows 25 s per call instead of
  2 s, so a busy keyring is not given up on mid-call.

## proton-sdk 0.17 - 2026-12-20

proton-auth-rs 0.6.0, proton-media-rs 0.6.0, proton-drive-tree-rs 0.5.0,
proton-gallery-drive-rs 0.5.0, proton-gallery-app-rs 0.5.0 and proton-rs
0.4.0.

### Security

- **Built on proton-sdk and proton-drive-rs 0.17.** 0.17 moves to rPGP 0.23,
  whose ml-dsa 0.1 fixes GHSA-hcp2-x6j4-29j7, GHSA-5x2r-hc65-25f9 and
  GHSA-h37v-hp6w-2pp8. The SDK's types are part of these crates' APIs, so
  each takes a new minor version. No code here changed.

## proton-sdk 0.16 - 2026-12-20

proton-auth-rs 0.5.0, proton-media-rs 0.5.0, proton-drive-tree-rs 0.4.0,
proton-gallery-drive-rs 0.4.0, proton-gallery-app-rs 0.4.0 and proton-rs
0.3.0.

### Changed

- **Built on proton-sdk and proton-drive-rs 0.16.** Their types are part of
  these crates' APIs, so each takes a new minor version. 0.16 fetches batch
  thumbnails in two requests per 150 files, keeps a slow block upload going
  at lower parallelism instead of failing it, and reads back a node as it is
  right after this client renames, moves or trashes it. No code here changed.

## Keyring calls with a deadline - 2026-12-19

proton-auth-rs 0.4.0.

### Changed

- **A keyring call with a prompt timeout gives up as a whole.** With
  `KeyringStore::prompt_timeout` set, every call now runs on its own thread
  and fails with `keyring_core::Error::NoStorageAccess` once the timeout and a
  15 s grace have passed, dropping the connection. 0.3.1 bounded only its own
  unlock prompt: when gnome-keyring crashed and restarted while a daemon read
  its session, that unlock failed, the call went on to the store, and the
  store's own unlock prompt, which has no time limit, kept the daemon from
  ever starting. A call given up leaves its thread to end whenever the
  provider answers.
- **Breaking:** `KeyringStore::with_entry` takes an `op` that is
  `Send + 'static` and returns a `T: Send + 'static`, since it may run on
  another thread.

## Bounded keyring unlock prompts - 2026-12-19

proton-auth-rs 0.3.1.

### Added

- **`KeyringStore::prompt_timeout`.** A call that finds the Secret Service
  keyring locked used to show the unlock prompt and wait for an answer for
  as long as the process ran: a daemon saving its session on the way out
  never exited. With a timeout set, the locked item or default collection is
  unlocked first with a prompt that gives up after that time, and the call
  fails with `keyring_core::Error::NoStorageAccess` if it is still locked. A
  zero timeout never shows the prompt. Opt-in; a store from `with_connector`,
  and the Windows and macOS stores, are unchanged.

## Faster Places and folder walks - 2026-12-14

proton-drive-tree-rs 0.3.1, proton-gallery-rs 0.2.4 and
proton-gallery-app-rs 0.3.5.

### Changed

- **A folder walk no longer waits a level at a time.** `walk` in
  proton-drive-tree-rs keeps up to `WalkOptions::concurrency` listings in
  flight and lists a folder as soon as its parent's listing returns, so one
  slow folder holds up only its own children. The result keeps its
  breadth-first order.
- **Places reads the catalog in one query.** `Catalog::location_index`
  returns every located photo and every photo that needs no lookup.
  `App::places_scan` hands the located photos back at once in
  `PlacesScan::located`, and `App::places_batch` reads only the photos still
  missing, so a scan of an unchanged library reads nothing.

### Added

- Failed location lookups are recorded (catalog schema v16) and tried again
  after ten minutes, doubling up to a week. `App::places_scan_retrying`
  reads them again at once, for a Retry the viewer asked for.

## Hiding photo by photo, and the hidden trash - 2026-12-12

proton-gallery-rs 0.2.3, proton-gallery-drive-rs 0.3.2 and
proton-gallery-app-rs 0.3.4.

### Added

- `AlbumPrivacy::hide` hides an album and leaves photos that cannot be
  hidden in the timeline, returning how many. Its default keeps the old all
  or nothing `set_hidden(true)`, so connectors that do not override it work
  as before.
- `App::take_server_hiding_notices`: sentences for the user when the server
  refused to hide an album, or left some of its photos in the timeline.
  Each is said once per album and outcome. Before, a refusal was only
  logged.
- `AlbumPrivacy::hidden_trash` and `App::server_hidden_trash`: trashed
  photos of hidden albums, which Proton's trash listing leaves out.
- `Catalog::removed_photos` and `Catalog::forget_photo_removals` in
  proton-gallery-rs.

### Fixed

- A gallery that recorded a hidden album or its photos as removed before
  0.3.2 kept them out for good: the album never appeared, not even with
  hidden albums unlocked, and photos added to it never showed in it. The
  0.3.2 fix only stopped new such removals. Each album sync now takes the
  album and its listed photos off the removed list when they read by ID,
  untrashed, so the next sync after the update brings them back. Nothing
  extra is asked of the server while the catalog holds no such removal.

## Filtered outlines - 2026-12-11

proton-gallery-rs 0.2.2 and proton-gallery-app-rs 0.3.3.

### Added

- `OutlineFilter` keeps only some media of a view's outline. It can keep
  photos, videos, screenshots (images named `Screenshot…`) or panoramas
  (at least 2:1, shape known), and favorites. On the Photos timeline, it can
  also keep only phone media Proton has no copy of yet, or only media in
  Proton. The filter is applied in SQLite, as the favorites filter was.
  Use `Catalog::timeline_outline_matching`, `Catalog::source_outline_matching`
  and `App::outline_matching`. The functions that existed before keep their
  signatures.

## Hidden albums stay listed - 2026-12-10

proton-gallery-app-rs 0.3.2.

### Fixed

- On a server that hides albums itself, the gallery forgot a hidden album.
  The server reports a hidden album and its photos as deleted in its events,
  and the gallery recorded them as removed, which kept the album out of every
  later album sync: it showed nowhere, not even with hidden albums unlocked.
  A deleted node that still reads by ID, untrashed, is now an update. Nodes
  that are really gone stay removed, and sessions without album privacy
  (Proton) make no extra request. Found by an end-to-end run against Axion.

## Albums hidden by the server - 2026-12-10

proton-gallery-rs 0.2.1, proton-gallery-drive-rs 0.3.1 and
proton-gallery-app-rs 0.3.1.

### Added

- `connector::AlbumPrivacy` in proton-gallery-drive-rs: a server that hides
  albums itself, as Axion does, keeps a hidden album and its photos out of
  every Proton listing. A connector offers it through
  `ServerConnector::album_privacy` (default: none); an app that embeds the
  gallery in its own session passes it to `App::open_embedded_with_privacy`
  or `AuthService::with_album_privacy`.
- On such a server the gallery hides an album on the server too. The gallery
  configuration stays the record shared between devices: an album hidden or
  shown in the app is hidden or shown on the server at the next
  configuration sync, and one hidden or shown on the server (e.g. in its web
  app) follows in the app. The first sync keeps every hide from both sides.
- The album sync reads the server's hidden albums along with Proton's album
  list, so they are not taken for deleted.
- Catalog schema 15: `server_hidden_albums`, what the server hid when it last
  agreed with the configuration (`Catalog::server_hidden_albums`,
  `set_server_hidden_albums`).

## proton-sdk 0.15 and server connectors - 2026-12-08

proton-gallery-drive-rs 0.3.0, proton-gallery-app-rs 0.3.0, proton-auth-rs
0.3.0, proton-drive-tree-rs 0.3.0 and proton-media-rs 0.4.0. The crates that
do not use the SDK are unchanged.

### Added

- `connector::ServerConnector` in proton-gallery-drive-rs: how an app signs in
  to a server other than Proton. proton-rs never reads a server address or
  calls a server's own API; the app's connector turns an address into an SDK
  configuration and keeps its own state (e.g. a pinned key) with the saved
  session. Install one with `AuthService::with_connector` or
  `App::open_with_connector`.
- `AuthService::parse_server`, `has_connector` and `client_configuration`;
  `App::sign_in_at` takes the address the user typed.

### Changed

- Built on proton-sdk and proton-drive-rs 0.15.1, up from 0.14.
- Without a connector, a saved session on another server is refused instead
  of being resumed against Proton.
- A human-verification challenge links to the verification page of the
  session's own server, and to none when that server has none: a server's
  token is never sent to Proton's page.

### Deprecated

- `AuthService::hosted` and `App::open_hosted`: renamed `embedded` and
  `open_embedded`. They meant an app that embeds the gallery in its own
  session, not a self-hosted server.

## proton-sdk 0.14 - 2026-12-07

proton-rs 0.2.0, proton-base-rs 0.2.0, proton-gallery-rs 0.2.0,
proton-gallery-drive-rs 0.2.0, proton-gallery-app-rs 0.2.0, proton-auth-rs
0.2.0, proton-media-rs 0.3.0 and proton-drive-tree-rs 0.2.0. proton-map-rs is
unchanged.

### Changed

- Built on proton-sdk and proton-drive-rs 0.14, up from 0.12. Their types are
  part of these crates' APIs, so an app moves to 0.14 together with them; two
  SDK versions in one build do not share sessions or clients.
- rusqlite 0.43, up from 0.41. The suite still links one bundled SQLite, so an
  app that uses rusqlite itself needs 0.43 too.
- `homepage` is gone from the manifests: it named the repository, which
  `repository` already gives.

## proton-media-rs [0.2.1] - 2026-11-29

### Added

- `stream::READAHEAD_IN_FLIGHT` (2): the most prefetches one stream runs at
  once.

### Changed

- `RangeStream` read-ahead stays behind the reads a viewer waits on:
  - At most two prefetches run at once, nearest block first, and each read
    tops the window up. Before, the whole window started together and split
    the connection between the block needed next and the ones needed last.
  - It starts only once the reader has read on past the block it opened or
    seeked into. Opening a file reads the head, jumps to the index at the tail
    and jumps back, and a prefetch from each of those reads competed with the
    next one.
  - A seek keeps the prefetches inside the window it lands in, so a skip
    forward onto a block already on its way waits for it instead of aborting
    it and fetching it again. The rest are cancelled as before.
  - A read no longer queues a second prefetch of a block already in flight.

## proton-gallery-app-rs [0.1.2] - 2026-11-28

### Added

- `App::find_missing_thumbnails` asks Proton which Photos assets have no
  thumbnail at all, in batches and without downloading an image. It is a
  diagnostic and is never called while loading the grid.

### Changed

- A Photos thumbnail or preview that Proton has just said does not exist is
  not asked for again. `App::thumbnail`, `small_thumbnail` and `preview`
  return `None` at once for 30 minutes, so the caller goes straight to its
  own fallback. The answer is kept in memory for at most 4,096 photos. A
  Photos event for the photo, a gap in the event feed or a new session
  drops it. A failed or timed-out request records nothing.
- Built against `proton-sdk` and `proton-drive-rs` 0.12.9.

## proton-gallery-drive-rs [0.1.4] - 2026-11-28

### Added

- `ProtonPhotosSource::missing_thumbnails` returns the assets among those
  given that Proton reports without a thumbnail, through
  `ProtonPhotosClient::find_missing_thumbnails`. Only returned keys count as
  evidence. A failed call, an omitted key or a folder reports nothing.

### Changed

- Built against `proton-sdk` and `proton-drive-rs` 0.12.9.

## proton-gallery-app-rs [0.1.1] - 2026-11-22

### Changed

- `App::poll_gallery_configuration` also keeps Drive galleries current: it
  reads the change feed through `proton-drive-tree-rs`, and indexes a Drive
  gallery again when a photo or subfolder in any of its folders changed, or
  every Drive gallery after a gap in the feed. It returns `Some(false)` when it
  did, so the front ends reload as they do after a settings change.

## proton-gallery-drive-rs [0.1.3] - 2026-11-22

### Changed

- `galleries::scan_gallery` lists the folder tree with `proton-drive-tree-rs`'s
  walk first: six folders at a time, with a listing that drops retried. It then
  indexes each folder, root first and parents before children, without
  listing it a second time. A folder reached twice is indexed once rather than
  failing the scan with "Drive folder cycle or duplicate parent". The cap
  stays at 10,000 albums.

## proton-drive-tree-rs [0.1.0] - 2026-11-22

### Added

- First release. `DriveTree`: a public link or an account folder behind one
  surface (moved from Proton Stream's `ShareClient`). `walk`: a breadth-first,
  bounded-concurrency, retrying walk of a whole tree with a cycle check and an
  optional folder cap (moved from Proton Stream's crawl). `changes`: the Drive
  event feed as "which crawled trees changed" (`poll`, `TreeIndex`).

## proton-media-rs [0.2.0] - 2026-11-22

### Added

- `stream`: seekable, cached byte streams over block-stored files, moved here
  from Proton Stream's `pstr-stream`. `StreamSource` opens files through a
  `RevisionOpener` and keeps open ones in an LRU with single-flight opens;
  `RangeStream` serves byte ranges through a shared byte-budgeted memory ring
  and the disk cache, reads ahead, and cancels read-ahead on a seek. Generic
  over any `FileKey`, whose `Display` form keys the disk cache.
- `stream::FileBlocks` (a finished download as a block source) and, behind the
  new feature `drive`, `stream::RevisionBlocks` (a Proton revision, with a
  block fetch retried when the SDK calls the failure retriable).
- `Error::NotFound`, `Error::Shared` and `Error::Source`; `From<Shared>` for
  `Error`.

## proton-gallery-rs [0.1.5] - 2026-11-21

### Fixed

- Reconciling a Photos album no longer advances the Photos revision when the
  album is unchanged. `sync_photo_album` and `forget_photo_album` advance it
  only when the album's name or photos changed. Apps reload their open view
  on every revision, so an account with many albums reset its timeline (and
  dropped in-flight thumbnail loads) every few seconds during sync.

## proton-map-rs [0.1.0] - 2026-11-21

### Added

- New crate: an offline vector basemap. A PMTiles v3 reader (and writer
  behind feature `writer`), a vector tile decoder, a tiny-skia renderer with
  light and dark styles and collision-free town labels, and a byte-budgeted
  tile cache. The workspace's `basemap` tool builds the archive from Natural
  Earth and GeoNames. See `crates/proton-map-rs/CHANGELOG.md`.

## proton-gallery-rs [0.1.4] - 2026-11-21

### Added

- `camera`: the Places map camera shared by the frontends. `Camera` pans,
  zooms around a pointer, fits a set of points, converts between screen and
  world coordinates, and lists the basemap tiles (`TileView`) that cover the
  view at the closest tile level. `scale_bar` picks a round scale bar length.
- `places::place_labels` decides which place names fit without covering
  another marker or name.

### Changed

- `places::cluster` keeps markers `MARKER_GAP` px apart, and merges bubbles
  that grew into each other, so no two markers overlap.

## proton-gallery-rs [0.1.3] - 2026-11-20

### Changed

- `places::cluster` finds the bubble a marker joins through a grid of cells
  as wide as the farthest possible join, instead of comparing it against
  every bubble so far. Same bubbles, same members, same order. With 100,000
  markers spread out so that hundreds of bubbles show, a frame drops from
  about 0.2-0.6 s to 25-60 ms.

## proton-gallery-drive-rs [0.1.2] - 2026-11-20

### Changed

- Signing in runs through `proton_sdk::login` (proton-sdk 0.12.2), where the
  sequence from `proton_auth_rs::session` now lives. Same stored session, same
  messages, still never Proton's own text. The crate no longer depends on
  proton-auth-rs.

## proton-auth-rs [0.1.2] - 2026-11-20

### Deprecated

- The `session` module. Its sign-in steps moved into the SDK as
  `proton_sdk::login` (proton-sdk 0.12.2): `begin`, `Step`, `Pending`,
  `Unlocked` and `LoginError` (was `SignInError`). `SessionTokens` is replaced
  by the SDK's `ResumeParameters`, built with
  `ProtonApiSession::resume_parameters`; the password-mode numbers by
  `PasswordMode::to_wire`/`from_wire`; `verification_token` by
  `HumanVerification::token_from_message`. The module stays, unchanged, until
  0.2.0 removes it.

## proton-gallery-drive-rs [0.1.1] - 2026-11-20

### Changed

- Signing in runs through `proton_auth_rs::session`, the sequence the other
  apps share. Same stored session, same messages, and still never Proton's
  own text. A failed key unlock can still be retried on the same session.

## proton-auth-rs [0.1.1] - 2026-11-20

### Added

- `session` (feature `session`): one copy of the sign-in sequence the apps
  each had: `begin` (with an optional CAPTCHA credential),
  `Pending::second_factor`, then `Pending::mailbox_password` or
  `Pending::unlock` (both retryable on the same session), giving `Unlocked`
  with the key passphrases and salts. `SignInError` separates
  CAPTCHA gates, security-key-only accounts, blocked sign-ins, refused
  passwords, wrong codes and wrong mailbox passwords, and keeps Proton's
  response on the first three for apps that word them themselves. `SessionTokens` with
  `capture` and `resume_parameters`, the password-mode wire mapping, and
  `verification_token` for Proton's verification page messages.

## proton-media-rs [0.1.1] - 2026-11-20

### Added

- `ImageCache`: persistent picture cache (thumbnails, previews, posters) on
  the `DiskCache` guarantees, keyed by source, version and variant.
- `render` (feature `image`): decode with limits, EXIF orientation, fit to a
  box, encode as JPEG or PNG. Replaces three per-app copies.
- `SingleFlight::join`: shares the leader's typed result; a waiter whose
  leader is cancelled runs the work itself (proton-drive-linux's block fetch).
- `Error::Image`.

## proton-media-rs [0.1.0] - 2026-11-20

### Added

- `BlockMap` and `splice`: byte ranges over blocks of known, possibly uneven,
  sizes.
- `SingleFlight`: one in-flight call per key; waiters get the leader's result
  or its error message (`Shared`), and a cancelled leader never wedges a key.
- `DiskCache`: byte-budgeted LRU block cache on disk with a length sidecar
  written after the synced block, hashed paths and adoption of a previous
  run's entries.

All three moved from Proton Stream's `pstr-stream`, unchanged in behaviour and
on-disk layout.

## proton-base-rs [0.1.0] - 2026-11-20

### Added

- `Schema`: forward-only SQLite migrations in `PRAGMA user_version`, one
  transaction per step (SQL or code), refusing databases from newer builds.
  An optional `application_id` keeps an app from adopting a foreign or
  nonempty unknown database.
- `atomic::write`: crash-safe file replacement (unique temporary file, sync,
  rename, directory sync), owner-only by default; `read_json`/`write_json`
  behind feature `json`.


## proton-gallery-rs [0.1.2] - 2026-11-20

### Changed

- The catalog migrates through `proton_base_rs::Schema`. Same steps, same
  application id, same errors.

## proton-auth-rs [0.1.0] - 2026-11-20

### Added

- `SecretStore`, the credential-store interface shared by the apps, with
  `MemoryStore` and `Chunked` (splits values too long for one Windows
  credential, compatible with what Proton Stream already stored).
- `KeyringStore` (feature `keyring`) over `keyring-core`: Secret Service,
  Windows Credential Manager and macOS Keychain. Reads entries written by
  `keyring` 3. Reconnects once after a platform failure, and on the Secret
  Service replaces an item instead of editing its secret (moved from
  proton-drive-linux, where oo7 before 0.7.0 lost edited secrets on reboot).
  `set_bytes`/`get_bytes` for secrets that are not text.

## proton-gallery-rs [0.1.1] - 2026-11-20

### Added

- `grouping`: classify files as photo, video or camera raw, and group the
  files of one shot (RAW+JPEG pairs, Pixel raw captures and their covers, the
  server's live-photo relation) under one representative.
- `takeout`: read a Google Photos Takeout export (albums, capture times,
  locations, favorites, live photos) from its zip set without extracting it.
- `exiftime`: capture time from EXIF, honouring the offset tags.
- `similar`: perceptual difference hash for finding look-alike photos.

All four moved from proton-drive-linux, which now uses them from here, so
Proton Gallery can offer the same grouping and Takeout import.

## [0.1.0] - 2026-11-20

### Added

- `proton-gallery-rs`, `proton-gallery-drive-rs` and `proton-gallery-app-rs`,
  moved unchanged from Proton Gallery's `pg-core`, `pg-drive` and `pg-app`
  (proton-gallery commit b171232). proton-drive-linux pinned these by git
  revision; publishing them lets both apps use normal semver dependencies.
- `proton-rs` umbrella crate re-exporting them behind features.
