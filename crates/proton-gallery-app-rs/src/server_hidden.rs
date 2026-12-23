//! Albums the account's server hides itself (Axion's hidden albums).
//!
//! On such a server a hidden album and its photos are missing from every
//! Proton listing: the album list, the timeline and the events. The app
//! finds them through the connector's
//! [`AlbumPrivacy`](proton_gallery_drive_rs::connector::AlbumPrivacy) and
//! reads them by ID as usual. The gallery configuration stays the record of
//! what is hidden, shared with the app's other devices; the server follows
//! it, and a hide or show made on the server (e.g. in its web app) comes
//! back into it.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

use proton_drive_rs::ProtonPhotosClient;
use proton_gallery_drive_rs::auth::Account;
use proton_gallery_drive_rs::connector::AlbumPrivacy;
use proton_gallery_rs::configuration::AlbumIdentity;
use proton_gallery_rs::library::AlbumSettings;
use proton_gallery_rs::model::{NodeId, VolumeId};
use proton_sdk::ids::NodeUid;

/// What to do with an album the configuration and the server disagree on,
/// given what the server hid when they last agreed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Hidden in the app: hide it on the server.
    HideOnServer,
    /// Shown in the app: show it on the server.
    ShowOnServer,
    /// Hidden on the server: hide it in the app.
    HideHere,
    /// Shown on the server: show it in the app.
    ShowHere,
}

/// Bring `configured` (hidden in the gallery configuration) and `server`
/// (hidden on the server) in line, given `agreed` (what the server hid
/// when they last agreed). With nothing agreed yet, both sides' hides win,
/// so the first sync imports what the app hid and what the server hid.
pub(crate) fn plan(
    configured: &BTreeSet<AlbumIdentity>,
    server: &BTreeSet<AlbumIdentity>,
    agreed: &BTreeSet<AlbumIdentity>,
) -> Vec<(AlbumIdentity, Step)> {
    let mut steps = Vec::new();
    for album in configured.difference(server) {
        let step = if agreed.contains(album) {
            Step::ShowHere
        } else {
            Step::HideOnServer
        };
        steps.push((album.clone(), step));
    }
    for album in server.difference(configured) {
        let step = if agreed.contains(album) {
            Step::ShowOnServer
        } else {
            Step::HideHere
        };
        steps.push((album.clone(), step));
    }
    steps
}

/// Sentences for the user about the server's album hiding, each said once
/// per album and outcome while the app runs.
#[derive(Debug, Default)]
pub(crate) struct Notices {
    pending: Vec<String>,
    said: BTreeMap<AlbumIdentity, Outcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Refused(&'static str),
    Skipped(usize),
}

impl Notices {
    fn report(&mut self, album: &AlbumIdentity, outcome: Option<Outcome>) {
        let Some(outcome) = outcome else {
            self.said.remove(album);
            return;
        };
        if self.said.get(album) == Some(&outcome) {
            return;
        }
        self.pending.push(match &outcome {
            Outcome::Refused(reason) => format!(
                "A hidden album isn’t hidden on the server yet, so other apps still show it. {reason}"
            ),
            Outcome::Skipped(1) => "A hidden album is hidden on the server, but 1 of its photos \
                 couldn’t be hidden there and stays in the timeline in other apps. Shared photos \
                 can’t be hidden."
                .to_owned(),
            Outcome::Skipped(count) => format!(
                "A hidden album is hidden on the server, but {count} of its photos couldn’t be \
                 hidden there and stay in the timeline in other apps. Shared photos can’t be hidden."
            ),
        });
        self.said.insert(album.clone(), outcome);
    }
}

fn identity(uid: &NodeUid) -> Result<AlbumIdentity> {
    Ok(AlbumIdentity {
        volume: VolumeId::new(uid.volume_id.as_str())?,
        node: NodeId::new(uid.link_id.as_str())?,
        photos_album: true,
    })
}

fn uid(album: &AlbumIdentity) -> NodeUid {
    NodeUid::new(album.volume.as_str().into(), album.node.as_str().into())
}

impl App {
    /// What the server's album hiding has to tell the user since the last
    /// call: an album it refused to hide, or photos it left in the
    /// timeline. Each is said once while the app runs; empty on Proton.
    pub fn take_server_hiding_notices(&self) -> Vec<String> {
        std::mem::take(
            &mut self
                .server_hiding
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pending,
        )
    }

    fn report_server_hiding(&self, album: &AlbumIdentity, outcome: Option<Outcome>) {
        self.server_hiding
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .report(album, outcome);
    }

    /// Trashed photos of the server's hidden albums in photos volume
    /// `volume`; empty on a server that hides none itself.
    pub async fn server_hidden_trash(
        &self,
        account: &Account,
        volume: &str,
    ) -> Result<Vec<NodeUid>> {
        match self.album_privacy(account).await? {
            Some(privacy) => privacy.hidden_trash(volume).await.map_err(Error::message),
            None => Ok(vec![]),
        }
    }

    /// The account server's album hiding, if it has one.
    pub(crate) async fn album_privacy(
        &self,
        account: &Account,
    ) -> Result<Option<Arc<dyn AlbumPrivacy>>> {
        self.auth
            .album_privacy(account)
            .await
            .map_err(|error| Error::message(error.0))
    }

    /// The albums of photos volume `volume` the server hides, which Proton's
    /// album list leaves out. Empty on a server that hides none itself.
    pub(crate) async fn server_hidden_albums(
        &self,
        account: &Account,
        volume: &str,
    ) -> Result<Vec<NodeUid>> {
        match self.album_privacy(account).await? {
            Some(privacy) => privacy.hidden_albums(volume).await.map_err(Error::message),
            None => Ok(vec![]),
        }
    }

    /// Bring the server's hidden albums and the gallery configuration in
    /// line, and return the albums the server hides afterwards.
    pub(crate) async fn reconcile_server_hidden(
        &self,
        account: &Account,
        privacy: &dyn AlbumPrivacy,
        photos: &ProtonPhotosClient,
        volume: &str,
    ) -> Result<Vec<NodeUid>> {
        let in_volume =
            |album: &AlbumIdentity| album.photos_album && album.volume.as_str() == volume;
        let mut server = privacy
            .hidden_albums(volume)
            .await
            .map_err(Error::message)?
            .iter()
            .map(identity)
            .collect::<Result<BTreeSet<_>>>()?;
        let configured = self
            .catalog
            .hidden_configuration_albums(account.id.clone())
            .await?
            .into_iter()
            .filter(in_volume)
            .collect::<BTreeSet<_>>();
        let mut agreed = self
            .catalog
            .server_hidden_albums(account.id.clone())
            .await?;
        let elsewhere: Vec<_> = agreed
            .iter()
            .filter(|album| !in_volume(album))
            .cloned()
            .collect();
        agreed.retain(in_volume);
        let agreed = agreed.into_iter().collect::<BTreeSet<_>>();

        for (album, step) in plan(&configured, &server, &agreed) {
            match step {
                Step::HideOnServer => match privacy.hide(&uid(&album)).await {
                    Ok(skipped) => {
                        let outcome = (skipped > 0).then_some(Outcome::Skipped(skipped));
                        self.report_server_hiding(&album, outcome);
                        server.insert(album);
                    }
                    // A shared album stays hidden in the app only; the next
                    // sync tries again.
                    Err(error) => {
                        tracing::warn!("Couldn’t hide an album on the server: {error}");
                        self.report_server_hiding(&album, Some(Outcome::Refused(error)));
                    }
                },
                Step::ShowOnServer => match privacy.set_hidden(&uid(&album), false).await {
                    Ok(()) => {
                        self.report_server_hiding(&album, None);
                        server.remove(&album);
                    }
                    Err(error) => {
                        tracing::warn!("Couldn’t show an album on the server: {error}")
                    }
                },
                Step::HideHere | Step::ShowHere => {
                    self.set_hidden_here(account, photos, &album, step == Step::HideHere)
                        .await?;
                }
            }
        }
        let mut agreed: Vec<_> = server.iter().cloned().collect();
        agreed.extend(elsewhere);
        self.catalog
            .set_server_hidden_albums(account.id.clone(), agreed)
            .await?;
        Ok(server.iter().map(uid).collect())
    }

    /// Hide or show a Photos album in the gallery configuration, indexing
    /// it first when the app has not seen it yet.
    async fn set_hidden_here(
        &self,
        account: &Account,
        photos: &ProtonPhotosClient,
        album: &AlbumIdentity,
        hidden: bool,
    ) -> Result<()> {
        let uid = uid(album);
        let mut spec = crate::albums::album_spec(&account.id, &uid, "")?;
        let settings = self.catalog.album_settings(spec.id.clone()).await?;
        if settings.hidden == hidden {
            return Ok(());
        }
        let change = AlbumSettings { hidden, ..settings };
        match self
            .catalog
            .set_album_settings(spec.id.clone(), change.clone())
            .await
        {
            Ok(_) => Ok(()),
            // Not indexed yet: an album shown elsewhere needs nothing, one
            // hidden elsewhere is indexed so its hide is recorded.
            Err(proton_gallery_rs::Error::NotFound) if hidden => {
                let Some(node) = photos
                    .get_node(&uid)
                    .await
                    .map_err(crate::albums::album_failure("check a hidden album"))?
                else {
                    return Ok(());
                };
                spec.label = node.name;
                self.catalog.register_source(spec.clone()).await?;
                self.catalog
                    .set_source_kind(spec.id.clone(), SourceKind::Album)
                    .await?;
                self.catalog.set_album_settings(spec.id, change).await?;
                Ok(())
            }
            Err(proton_gallery_rs::Error::NotFound) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(node: &str) -> AlbumIdentity {
        AlbumIdentity {
            volume: VolumeId::new("v").unwrap(),
            node: NodeId::new(node).unwrap(),
            photos_album: true,
        }
    }

    fn set(nodes: &[&str]) -> BTreeSet<AlbumIdentity> {
        nodes.iter().map(|node| album(node)).collect()
    }

    #[test]
    fn notices_are_said_once_per_album_and_outcome() {
        let mut notices = Notices::default();
        notices.report(&album("a"), Some(Outcome::Skipped(2)));
        notices.report(&album("a"), Some(Outcome::Skipped(2)));
        assert_eq!(notices.pending.len(), 1);
        assert!(notices.pending[0].contains("2 of its photos"));
        notices.report(&album("a"), Some(Outcome::Refused("No.")));
        assert_eq!(notices.pending.len(), 2);
        notices.report(&album("a"), None);
        notices.report(&album("a"), Some(Outcome::Refused("No.")));
        assert_eq!(notices.pending.len(), 3);
        assert!(notices.pending[2].ends_with("No."));
    }

    #[test]
    fn the_first_sync_keeps_every_hide() {
        assert_eq!(
            plan(&set(&["app"]), &set(&["server"]), &set(&[])),
            [
                (album("app"), Step::HideOnServer),
                (album("server"), Step::HideHere)
            ]
        );
    }

    #[test]
    fn a_show_on_either_side_reaches_the_other() {
        // Both hid `a` and `b` last time; the app showed `a`, the server `b`.
        assert_eq!(
            plan(&set(&["b"]), &set(&["a"]), &set(&["a", "b"])),
            [
                (album("b"), Step::ShowHere),
                (album("a"), Step::ShowOnServer)
            ]
        );
    }

    #[test]
    fn agreement_needs_nothing() {
        assert!(plan(&set(&["a"]), &set(&["a"]), &set(&["a"])).is_empty());
        assert!(plan(&set(&[]), &set(&[]), &set(&["gone"])).is_empty());
    }
}
