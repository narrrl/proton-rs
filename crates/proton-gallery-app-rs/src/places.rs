//! Incremental location indexing of the visible Proton Photos timeline.
//!
//! What was read once stays read: [`App::places_scan`] hands back every photo
//! whose location the catalog holds at its current revision, from one query,
//! and [`App::places_batch`] only ever reads the photos still missing. A scan
//! of a library that has not changed reads nothing, so opening Places after a
//! sync costs one query, not a walk through the whole timeline. A photo whose
//! location could not be read is left alone for a while (see
//! [`proton_gallery_rs::places::location_retry_delay`]) unless the scan is
//! started with [`App::places_scan_retrying`].
use crate::{App, Error, Generation, Outline, Result, View};
use futures_util::{StreamExt, stream};
use proton_gallery_rs::model::{Asset, MediaKind};
use proton_gallery_rs::places::{Coordinates, embedded_coordinates};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

pub const SCAN_BATCH: usize = 24;
const EXIF_PREFIX: u64 = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
static EXIF_READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

#[derive(Debug)]
pub struct PlacesScan {
    pub outline: Arc<Outline>,
    /// The photos of `outline` already located, in its order. A front end
    /// shows these at once; the batches only add to them.
    pub located: Vec<LocatedPhoto>,
    /// Per index of `outline`: whether it still has to be read. The batches
    /// read these and skip the rest.
    pending: Vec<bool>,
    generation: Generation,
    demo: bool,
}

impl PlacesScan {
    /// How many photos the batches still have to read.
    pub fn pending(&self) -> usize {
        self.pending.iter().filter(|pending| **pending).count()
    }
}

#[derive(Debug, Clone)]
pub struct LocatedPhoto {
    pub index: usize,
    pub name: String,
    pub coordinates: Coordinates,
    pub place: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PlacesBatch {
    pub photos: Vec<LocatedPhoto>,
    pub next: usize,
    /// How many pending photos this batch read, located or not.
    pub read: usize,
    pub failed: usize,
}

impl App {
    /// Places as the catalog knows it, and what is left to read. Photos
    /// whose location failed recently are not read again yet.
    pub async fn places_scan(&self) -> Result<PlacesScan> {
        self.scan_places(false).await
    }

    /// [`Self::places_scan`], reading again the photos that failed, as a
    /// Retry the viewer asked for.
    pub async fn places_scan_retrying(&self) -> Result<PlacesScan> {
        self.scan_places(true).await
    }

    async fn scan_places(&self, retry: bool) -> Result<PlacesScan> {
        let generation = self.generation();
        let account = self.auth.account().await?;
        let volume = self.photos_volume(&account.id).await?;
        let visible = self.outline(View::Photos).await?;
        let mut outline = Outline::default();
        for (index, key) in visible.keys.into_iter().enumerate() {
            if key.account == account.id && Some(&key.volume) == volume.as_ref() {
                outline.keys.push(key);
                outline.ids.push(visible.ids[index].clone());
                outline.ratios.push(visible.ratios[index]);
                outline.times.push(visible.times[index]);
            }
        }
        let index = match volume.as_ref() {
            Some(volume) => {
                self.catalog
                    .location_index(
                        account.id.to_string(),
                        volume.to_string(),
                        if retry { i64::MAX } else { unix_now() },
                    )
                    .await?
            }
            None => Default::default(),
        };
        let mut located = Vec::new();
        let pending = outline
            .keys
            .iter()
            .enumerate()
            .map(|(position, key)| {
                if let Some(known) = index.located.get(key.node.as_str()) {
                    located.push(LocatedPhoto {
                        index: position,
                        name: known.name.clone(),
                        coordinates: known.at,
                        place: proton_gallery_rs::places::nearest(
                            known.at.latitude,
                            known.at.longitude,
                        )
                        .map(|city| city.name.to_owned()),
                    });
                }
                !index.settled.contains(key.node.as_str())
            })
            .collect();
        self.ensure_current(generation)?;
        Ok(PlacesScan {
            outline: Arc::new(outline),
            located,
            pending,
            generation,
            demo: false,
        })
    }

    pub async fn demo_places(&self) -> Result<PlacesScan> {
        let outline = self.outline(View::Source("demo".into())).await?;
        Ok(PlacesScan {
            pending: vec![true; outline.len()],
            outline: Arc::new(outline),
            located: Vec::new(),
            generation: self.generation(),
            demo: true,
        })
    }

    /// Read the next photos still pending at or after outline index `start`,
    /// up to [`SCAN_BATCH`] of them. `next` is the outline index to go on
    /// from; the scan is done when it reaches the outline's length. Only what
    /// was read is in `photos`: the rest is in [`PlacesScan::located`].
    ///
    /// Cached coordinates are available even when a request to Proton fails.
    /// A failed lookup is noted and read again once its retry time is past.
    pub async fn places_batch(&self, scan: &PlacesScan, start: usize) -> Result<PlacesBatch> {
        self.ensure_current(scan.generation)?;
        if scan.demo {
            let photos = [
                ("Berlin", 52.52, 13.405),
                ("Berlin", 52.52, 13.405),
                ("Paris", 48.86, 2.35),
                ("Oslo", 59.91, 10.75),
                ("Reykjavík", 64.14, -21.94),
            ]
            .into_iter()
            .enumerate()
            .filter(|(index, _)| *index < scan.outline.len())
            .map(|(index, (name, latitude, longitude))| LocatedPhoto {
                index,
                name: format!("Photo {} in {name}", index + 1),
                coordinates: Coordinates {
                    latitude,
                    longitude,
                },
                place: Some(name.into()),
            })
            .collect();
            return Ok(PlacesBatch {
                next: scan.outline.len(),
                read: scan.outline.len().saturating_sub(start),
                photos,
                failed: 0,
            });
        }
        let _operations = self.operations.read().await;
        self.require_gallery_visibility().await?;
        let account = self.auth.account().await?;
        let start = start.min(scan.outline.len());
        let mut positions = Vec::with_capacity(SCAN_BATCH);
        let mut next = scan.outline.len();
        for (position, pending) in scan.pending.iter().enumerate().skip(start) {
            if positions.len() == SCAN_BATCH {
                next = position;
                break;
            }
            if *pending {
                positions.push(position);
            }
        }
        let mut batch = PlacesBatch {
            next,
            read: positions.len(),
            ..Default::default()
        };
        if positions.is_empty() {
            return Ok(batch);
        }
        let keys: Vec<_> = positions
            .iter()
            .map(|&position| scan.outline.keys[position].clone())
            .collect();
        let visible = self.catalog.visible_location_keys(keys.clone()).await?;
        let assets = self.catalog.assets_by_key(keys).await?;
        let mut candidates = Vec::new();
        for (position, asset) in positions.into_iter().zip(assets) {
            if let Some(asset) = asset.filter(|asset| {
                asset.kind == MediaKind::Image
                    && asset.key.account == account.id
                    && visible.contains(&asset.key)
            }) {
                candidates.push((position, asset));
            }
        }
        let cached = self
            .catalog
            .photo_locations(
                candidates
                    .iter()
                    .map(|(_, asset)| {
                        (
                            asset.key.clone(),
                            asset.revision.as_ref().map(ToString::to_string),
                        )
                    })
                    .collect(),
            )
            .await?;
        let photos = proton_drive_rs::ProtonPhotosClient::from_drive_client(account.drive.clone());
        let unknown: Vec<_> = candidates
            .iter()
            .zip(&cached)
            .filter(|(_, status)| status.is_none())
            .map(|((_, asset), _)| proton_gallery_drive_rs::node_uid(&asset.key))
            .collect();
        let mut nodes = if unknown.is_empty() {
            HashMap::new()
        } else {
            tokio::select! {
                biased;
                _ = account.cancel.cancelled() => return Err(Error::Cancelled),
                response = tokio::time::timeout(REQUEST_TIMEOUT, photos.enumerate_nodes(&unknown)) => {
                    response.ok().and_then(std::result::Result::ok).unwrap_or_default()
                        .into_iter().filter(|node| !node.trashed)
                        .map(|node| (node.uid.clone(), node)).collect()
                }
            }
        };
        let work = candidates
            .into_iter()
            .zip(cached)
            .map(|((index, asset), cached)| {
                let node = nodes.remove(&proton_gallery_drive_rs::node_uid(&asset.key));
                let drive = &account.drive;
                async move {
                    let fresh = cached.is_none();
                    // Known before the picture is ever opened, so the grid can
                    // give it its place.
                    let shape = node
                        .as_ref()
                        .and_then(|node| node.photo.as_ref()?.media)
                        .and_then(|media| media.display_size());
                    let location = if let Some(cached) = cached {
                        Ok(cached)
                    } else if let Some(node) = node {
                        if let Some(location) = node
                            .photo
                            .and_then(|metadata| metadata.location)
                            .and_then(|location| {
                                Coordinates::new(location.latitude, location.longitude)
                            })
                        {
                            Ok(Some(location))
                        } else {
                            read_embedded_location(drive, &asset).await
                        }
                    } else {
                        Err(())
                    };
                    (index, asset, fresh, location, shape)
                }
            });
        let completed = tokio::select! {
            biased;
            _ = account.cancel.cancelled() => return Err(Error::Cancelled),
            completed = stream::iter(work).buffered(4).collect::<Vec<_>>() => completed,
        };
        let mut found = Vec::new();
        let mut failures = Vec::new();
        for (index, asset, fresh, location, shape) in completed {
            if let Some((width, height)) = shape
                && let Err(error) = self
                    .catalog
                    .remember_shape(asset.key.clone(), width, height)
                    .await
            {
                tracing::debug!(%error, "A photo’s claimed size was not kept");
            }
            let Ok(location) = location else {
                batch.failed += 1;
                failures.push((asset.key, asset.revision.as_ref().map(ToString::to_string)));
                continue;
            };
            if fresh {
                found.push((
                    asset.key,
                    asset.revision.as_ref().map(ToString::to_string),
                    location,
                ));
            }
            if let Some(coordinates) = location {
                batch.photos.push(LocatedPhoto {
                    index,
                    name: asset.name,
                    coordinates,
                    place: proton_gallery_rs::places::nearest(
                        coordinates.latitude,
                        coordinates.longitude,
                    )
                    .map(|city| city.name.to_owned()),
                });
            }
        }
        self.ensure_current(scan.generation)?;
        self.require_gallery_visibility().await?;
        if !found.is_empty() {
            self.catalog.store_photo_locations(found).await?;
        }
        self.catalog
            .store_location_failures(failures, unix_now())
            .await?;
        let visible = self
            .catalog
            .visible_location_keys(
                batch
                    .photos
                    .iter()
                    .map(|photo| scan.outline.keys[photo.index].clone())
                    .collect(),
            )
            .await?;
        batch
            .photos
            .retain(|photo| visible.contains(&scan.outline.keys[photo.index]));
        Ok(batch)
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

async fn read_embedded_location(
    drive: &proton_drive_rs::ProtonDriveClient,
    asset: &Asset,
) -> Result<Option<Coordinates>, ()> {
    let name = asset.name.to_ascii_lowercase();
    let supports_exif = matches!(
        name.rsplit('.').next().unwrap_or_default(),
        "jpg"
            | "jpeg"
            | "tif"
            | "tiff"
            | "heic"
            | "heif"
            | "png"
            | "webp"
            | "dng"
            | "arw"
            | "cr2"
            | "nef"
    ) || matches!(asset.mime.as_str(), "image/jpeg" | "image/tiff");
    if !supports_exif {
        return Ok(None);
    }
    let _permit = EXIF_READS.acquire().await.map_err(|_| ())?;
    let uid = proton_gallery_drive_rs::node_uid(&asset.key);
    let fetch = async {
        let reader = if let Some(revision) = &asset.revision {
            drive.open_revision_at(&uid, revision.as_str()).await?
        } else {
            drive.open_revision(&uid).await?
        };
        reader.read_at(0, reader.size().min(EXIF_PREFIX)).await
    };
    let bytes = tokio::time::timeout(REQUEST_TIMEOUT, fetch)
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    Ok(embedded_coordinates(&bytes))
}
