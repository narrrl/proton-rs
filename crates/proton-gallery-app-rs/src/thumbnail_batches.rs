//! Thumbnails asked for at about the same time, fetched together.
//!
//! A grid asks for one picture per tile. On its own each takes three requests:
//! the photo's details, the address of the picture, and the picture. Together
//! the first two are one request each for the whole batch.
//!
//! The first tile opens a batch and the ones after it join. It closes after
//! [`WAIT`], or at once when it holds [`FULL`] pictures. Only [`AT_ONCE`]
//! batches are fetched at a time, and one that has to wait for its turn stays
//! open meanwhile, so a grid that scrolls fast gets larger batches instead of
//! more of them.
//!
//! Each picture goes to its tile as soon as it is there, and a failure only to
//! the tile it belongs to. A tile that no longer waits is left out, and a batch
//! nobody waits for ends.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proton_drive_rs::{FileThumbnail, ThumbnailType};
use proton_sdk::error::ProtonError;
use proton_sdk::ids::NodeUid;
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};

use crate::Generation;

/// How long a batch waits for more tiles. Short enough not to be seen.
const WAIT: Duration = Duration::from_millis(8);
/// Pictures in one batch, about a screen of tiles.
const FULL: usize = 60;
/// Batches fetched at a time. Each downloads several pictures at once itself.
const AT_ONCE: usize = 3;

type Thumbnail = Result<Option<Vec<u8>>, ProtonError>;
/// What a batch hands each picture to.
pub type Deliver = Box<dyn FnMut(FileThumbnail) + Send>;

/// What pictures must have in common to share a batch.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Group {
    /// The session they are asked for with.
    pub generation: Generation,
    pub in_photos: bool,
    pub kind: ThumbnailType,
}

struct Tile {
    uid: NodeUid,
    reply: oneshot::Sender<Thumbnail>,
}

struct Batch {
    tiles: Vec<Tile>,
    full: Arc<Notify>,
    /// Every waiting tile holds a clone, so the batch learns when none is left.
    waiting: mpsc::Sender<()>,
}

pub struct ThumbnailBatches {
    open: Arc<Mutex<HashMap<Group, Batch>>>,
    turns: Arc<Semaphore>,
}

impl Default for ThumbnailBatches {
    fn default() -> Self {
        Self {
            open: Arc::default(),
            turns: Arc::new(Semaphore::new(AT_ONCE)),
        }
    }
}

impl ThumbnailBatches {
    /// The picture of `uid`, or `None` if it has none of this kind. `fetch`
    /// downloads the pictures of a whole batch; it is used if this call is the
    /// one that opens it.
    pub async fn get<F, Fetching>(&self, group: Group, uid: NodeUid, fetch: F) -> Thumbnail
    where
        F: FnOnce(Vec<NodeUid>, Deliver) -> Fetching + Send + 'static,
        Fetching: Future<Output = ()> + Send + 'static,
    {
        let (reply, answer) = oneshot::channel();
        let tile = Tile { uid, reply };
        let _waiting = {
            let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
            match open.get_mut(&group) {
                Some(batch) => {
                    batch.tiles.push(tile);
                    let waiting = batch.waiting.clone();
                    if batch.tiles.len() >= FULL {
                        batch.full.notify_one();
                    }
                    waiting
                }
                None => {
                    let (waiting, nobody_waits) = mpsc::channel(1);
                    let full = Arc::new(Notify::new());
                    let batch = Batch {
                        tiles: vec![tile],
                        full: full.clone(),
                        waiting: waiting.clone(),
                    };
                    open.insert(group, batch);
                    let (open, turns) = (self.open.clone(), self.turns.clone());
                    tokio::spawn(run(open, turns, group, full, nobody_waits, fetch));
                    waiting
                }
            }
        };
        answer.await.unwrap_or_else(|_| {
            Err(ProtonError::invalid_operation(
                "the thumbnail was not answered for",
            ))
        })
    }
}

async fn run<F, Fetching>(
    open: Arc<Mutex<HashMap<Group, Batch>>>,
    turns: Arc<Semaphore>,
    group: Group,
    full: Arc<Notify>,
    mut nobody_waits: mpsc::Receiver<()>,
    fetch: F,
) where
    F: FnOnce(Vec<NodeUid>, Deliver) -> Fetching,
    Fetching: Future<Output = ()>,
{
    tokio::select! {
        () = tokio::time::sleep(WAIT) => {}
        () = full.notified() => {}
    }
    let _turn = turns.acquire().await;
    let batch = open
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&group);
    let Some(batch) = batch else { return };
    drop(batch.waiting);
    let mut tiles: HashMap<NodeUid, Vec<oneshot::Sender<Thumbnail>>> = HashMap::new();
    let mut uids = Vec::new();
    for tile in batch.tiles {
        if tile.reply.is_closed() {
            continue;
        }
        let same = tiles.entry(tile.uid.clone()).or_default();
        if same.is_empty() {
            uids.push(tile.uid);
        }
        same.push(tile.reply);
    }
    if uids.is_empty() {
        return;
    }
    let deliver = Box::new(move |found: FileThumbnail| {
        let mut waiting = tiles.remove(&found.file_uid).unwrap_or_default();
        let last = waiting.pop();
        let thumbnail = match found.result {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) if found.missing => Ok(None),
            Err(error) => Err(error),
        };
        for tile in waiting {
            let _ = tile.send(match &thumbnail {
                Ok(bytes) => Ok(bytes.clone()),
                Err(error) => Err(ProtonError::invalid_operation(error.to_string())),
            });
        }
        if let Some(tile) = last {
            let _ = tile.send(thumbnail);
        }
    });
    tokio::select! {
        () = fetch(uids, deliver) => {}
        _ = nobody_waits.recv() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proton_sdk::ids::{LinkId, VolumeId};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PHOTOS: Group = Group {
        generation: Generation(1),
        in_photos: true,
        kind: ThumbnailType::Thumbnail,
    };

    fn uid(n: usize) -> NodeUid {
        NodeUid::new(VolumeId::new("volume"), LinkId::new(format!("{n}")))
    }

    fn name(uid: &NodeUid) -> usize {
        uid.link_id.as_str().parse().unwrap()
    }

    /// The batches fetched, by the tiles in them.
    type Fetched = Arc<Mutex<Vec<Vec<usize>>>>;

    /// A fetch that notes its batch and answers every tile after 50 ms with its
    /// number. A tile whose number ends in 7 fails, one that ends in 9 has no
    /// picture.
    fn fetch(
        fetched: &Fetched,
    ) -> impl FnOnce(Vec<NodeUid>, Deliver) -> futures_util::future::BoxFuture<'static, ()>
    + Send
    + 'static
    + use<> {
        let fetched = fetched.clone();
        move |uids, mut deliver| {
            Box::pin(async move {
                fetched
                    .lock()
                    .unwrap()
                    .push(uids.iter().map(name).collect());
                tokio::time::sleep(Duration::from_millis(50)).await;
                for uid in uids {
                    let n = name(&uid);
                    let failed = ProtonError::invalid_operation("broken");
                    let mut found = match n % 10 {
                        7 | 9 => FileThumbnail::err(uid, failed),
                        _ => FileThumbnail::ok(uid, vec![n as u8]),
                    };
                    found.missing = n % 10 == 9;
                    deliver(found);
                }
            })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_screen_of_tiles_is_one_batch_and_each_gets_its_own_answer() {
        let batches = ThumbnailBatches::default();
        let fetched = Fetched::default();
        let asked = (0..FULL).map(|n| batches.get(PHOTOS, uid(n), fetch(&fetched)));
        let got = futures_util::future::join_all(asked).await;
        assert_eq!(fetched.lock().unwrap().len(), 1);
        for (n, thumbnail) in got.into_iter().enumerate() {
            match n % 10 {
                7 => assert!(thumbnail.unwrap_err().to_string().contains("broken")),
                9 => assert_eq!(thumbnail.unwrap(), None),
                _ => assert_eq!(thumbnail.unwrap(), Some(vec![n as u8])),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn two_tiles_of_one_photo_share_its_picture() {
        let batches = ThumbnailBatches::default();
        let fetched = Fetched::default();
        let asked = [3, 3, 7, 7].map(|n| batches.get(PHOTOS, uid(n), fetch(&fetched)));
        let got = futures_util::future::join_all(asked).await;
        assert_eq!(*fetched.lock().unwrap(), [[3, 7]]);
        assert!(got[..2].iter().all(|t| t.as_ref().unwrap().is_some()));
        assert!(got[2..].iter().all(|t| t.is_err()));
    }

    #[tokio::test(start_paused = true)]
    async fn sessions_and_kinds_are_not_mixed() {
        let batches = ThumbnailBatches::default();
        let fetched = Fetched::default();
        let groups = [
            PHOTOS,
            Group {
                generation: Generation(2),
                ..PHOTOS
            },
            Group {
                kind: ThumbnailType::Preview,
                ..PHOTOS
            },
        ];
        let asked = groups.map(|group| batches.get(group, uid(1), fetch(&fetched)));
        futures_util::future::join_all(asked).await;
        assert_eq!(fetched.lock().unwrap().len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn tiles_that_come_while_batches_are_fetched_wait_together() {
        let batches = Arc::new(ThumbnailBatches::default());
        let fetched = Fetched::default();
        let mut tiles = tokio::task::JoinSet::new();
        // One tile every 10 ms: each would be a batch of its own.
        for n in 0..30 {
            let (batches, fetch) = (batches.clone(), fetch(&fetched));
            tiles.spawn(async move { batches.get(PHOTOS, uid(n), fetch).await });
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tiles.join_all().await;
        let fetched = fetched.lock().unwrap();
        assert_eq!(fetched.iter().map(Vec::len).sum::<usize>(), 30);
        assert!(fetched.len() < 25, "{fetched:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_tile_that_scrolled_away_is_left_out() {
        let batches = ThumbnailBatches::default();
        let fetched = Fetched::default();
        let mut gone = Box::pin(batches.get(PHOTOS, uid(1), fetch(&fetched)));
        assert!(futures_util::poll!(&mut gone).is_pending());
        drop(gone);
        let stays = batches.get(PHOTOS, uid(2), fetch(&fetched)).await;
        assert!(stays.unwrap().is_some());
        assert_eq!(*fetched.lock().unwrap(), [[2]]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_nobody_waits_for_is_given_up() {
        struct Ended(Arc<AtomicUsize>);
        impl Drop for Ended {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let batches = ThumbnailBatches::default();
        let ended = Arc::new(AtomicUsize::new(0));
        let guard = Ended(ended.clone());
        let endless = move |_: Vec<NodeUid>, deliver: Deliver| async move {
            let _held = (guard, deliver);
            std::future::pending::<()>().await;
        };
        let tile = batches.get(PHOTOS, uid(1), endless);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), tile)
                .await
                .is_err()
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(ended.load(Ordering::SeqCst), 1);
    }
}
