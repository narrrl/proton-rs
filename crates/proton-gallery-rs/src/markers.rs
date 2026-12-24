//! Photo markers for a map, grouped once for every zoom.
//!
//! [`cluster`](crate::places::cluster) groups what is on screen, so a marker
//! that scrolls out of view can change the groups of those that stay, and
//! they jump while the map is dragged. A [`MarkerIndex`] groups all photos
//! ahead of time, on a ladder of zoom levels. What a level shows does not
//! depend on the part of it that is on screen, and a marker always falls
//! apart into the markers of the level below it, never into others.

use crate::places::{MARKER_GAP, World, bubble_radius};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// The scale, in px per world width, of level 0: the world in one map tile.
const BASE_SCALE: f64 = 256.0;
/// Levels per doubling of the scale.
const STEPS: f64 = 2.0;
/// The number of levels: down to about 5 cm per px, where every two photos
/// that part at all have parted.
const LEVELS: usize = 41;

/// Several photos, or one, drawn as one marker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Marker {
    /// Where its largest group of photos is, so that a marker sits on a place
    /// photos were taken and not between two.
    pub at: World,
    /// The newest of its photos: the lowest index given to
    /// [`MarkerIndex::new`].
    pub cover: u32,
    /// The box around its photos.
    pub min: World,
    pub max: World,
    start: u32,
    end: u32,
    /// The levels it is shown on.
    coarsest: u8,
    finest: u8,
}

impl Marker {
    /// How many photos it stands for.
    pub fn photos(&self) -> usize {
        (self.end - self.start) as usize
    }

    /// Its radius on screen, in px.
    pub fn radius(&self) -> f64 {
        bubble_radius(self.photos())
    }
}

/// See the module's documentation.
#[derive(Debug, Default)]
pub struct MarkerIndex {
    /// Photo indices in an order that keeps the photos of every marker, on
    /// every level, next to each other.
    order: Vec<u32>,
    /// The markers of all levels, the smallest last, so that a small marker
    /// drawn next to a large one stays on top.
    markers: Vec<Marker>,
}

/// A marker while the index is built.
struct Node {
    at: World,
    /// The photos at `at`, which decide who keeps the place in a merge.
    weight: usize,
    photos: usize,
    /// The radius of its marker, in px.
    radius: f64,
    cover: u32,
    min: World,
    max: World,
    /// The levels it is shown on: `finest` is the one it was made for, and
    /// `coarsest` the one before it was merged into another.
    coarsest: usize,
    finest: usize,
    /// The nodes of the level below it was merged from.
    children: Vec<usize>,
}

impl MarkerIndex {
    /// Group `points`, newest photo first. Takes a moment for a large library,
    /// so not for the thread that draws.
    pub fn new(points: &[World]) -> Self {
        // The deepest level first: photos on the very same spot are one node.
        let mut spots: HashMap<(u64, u64), usize> = HashMap::new();
        let mut leaves: Vec<Vec<u32>> = Vec::new();
        let mut nodes: Vec<Node> = Vec::new();
        for (index, &at) in points.iter().enumerate() {
            if !at.x.is_finite() || !at.y.is_finite() {
                continue;
            }
            let spot = *spots
                .entry((at.x.to_bits(), at.y.to_bits()))
                .or_insert_with(|| {
                    nodes.push(Node {
                        at,
                        weight: 0,
                        photos: 0,
                        radius: 0.0,
                        cover: index as u32,
                        min: at,
                        max: at,
                        coarsest: 0,
                        finest: LEVELS - 1,
                        children: Vec::new(),
                    });
                    leaves.push(Vec::new());
                    nodes.len() - 1
                });
            leaves[spot].push(index as u32);
            nodes[spot].weight += 1;
            nodes[spot].photos += 1;
        }
        if nodes.is_empty() {
            return Self::default();
        }
        for node in &mut nodes {
            node.radius = bubble_radius(node.photos);
        }

        // Then each level from the one below it.
        let spots = nodes.len();
        let widest = bubble_radius(points.len());
        let mut current: Vec<usize> = (0..spots).collect();
        for level in (0..LEVELS).rev() {
            merge_level(&mut nodes, &mut current, level, widest);
        }

        // Walk the tree from the coarsest level, so that each marker's photos
        // end up in one run of `order`.
        let mut order = Vec::with_capacity(points.len());
        let mut spans = vec![(0u32, 0u32); nodes.len()];
        let mut stack: Vec<(usize, bool)> = current.iter().rev().map(|&n| (n, false)).collect();
        while let Some((node, done)) = stack.pop() {
            if done {
                spans[node].1 = order.len() as u32;
                continue;
            }
            spans[node].0 = order.len() as u32;
            if node < spots {
                order.extend_from_slice(&leaves[node]);
                spans[node].1 = order.len() as u32;
                continue;
            }
            stack.push((node, true));
            stack.extend(nodes[node].children.iter().rev().map(|&n| (n, false)));
        }

        let mut markers: Vec<Marker> = nodes
            .iter()
            .zip(spans)
            // Merged again on the level it was made for, so never shown.
            .filter(|(node, _)| node.coarsest <= node.finest)
            .map(|(node, (start, end))| Marker {
                at: node.at,
                cover: node.cover,
                min: node.min,
                max: node.max,
                start,
                end,
                coarsest: node.coarsest as u8,
                finest: node.finest as u8,
            })
            .collect();
        markers.sort_unstable_by_key(|m| (std::cmp::Reverse(m.photos()), m.cover, m.start));
        Self { order, markers }
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The markers of a map drawn at `scale` px per world width, the largest
    /// first. No two overlap at that scale. They stay the same until the scale
    /// has changed enough for other groups.
    pub fn at_scale(&self, scale: f64) -> impl DoubleEndedIterator<Item = &Marker> {
        let level = ((scale / BASE_SCALE).log2() * STEPS).floor();
        // A scale that is no number compares false and gets the coarsest.
        let level = if level > 0.0 { level as usize } else { 0 };
        let level = level.min(LEVELS - 1) as u8;
        self.markers
            .iter()
            .filter(move |marker| (marker.coarsest..=marker.finest).contains(&level))
    }

    /// The photos behind `marker`, newest first.
    pub fn photos(&self, marker: &Marker) -> Vec<u32> {
        let mut photos = self
            .order
            .get(marker.start as usize..marker.end as usize)
            .unwrap_or_default()
            .to_vec();
        photos.sort_unstable();
        photos
    }

    /// The least scale at which `marker` has fallen apart, or `None` when its
    /// photos were taken on one spot.
    pub fn parts_at(&self, marker: &Marker) -> Option<f64> {
        let next = usize::from(marker.finest) + 1;
        (next < LEVELS).then(|| scale_of(next))
    }
}

fn scale_of(level: usize) -> f64 {
    BASE_SCALE * (level as f64 / STEPS).exp2()
}

/// The nodes of one level by where they are. The nodes of a cell are chained
/// through `next`, since a list for each cell would cost more than the search.
struct Grid {
    cell: f64,
    first: HashMap<(i64, i64), usize, BuildHasherDefault<CellHasher>>,
    next: Vec<Option<usize>>,
}

impl Grid {
    fn new(cell: f64, nodes: usize) -> Self {
        Self {
            cell,
            first: HashMap::with_capacity_and_hasher(nodes, BuildHasherDefault::default()),
            next: Vec::new(),
        }
    }

    fn cell_of(&self, at: World) -> (i64, i64) {
        (
            (at.x / self.cell).floor() as i64,
            (at.y / self.cell).floor() as i64,
        )
    }

    fn insert(&mut self, node: usize, at: World) {
        if self.next.len() <= node {
            self.next.resize(node + 1, None);
        }
        self.next[node] = self.first.insert(self.cell_of(at), node);
    }

    /// Every node in the cell of `at` and those beside it.
    fn around(&self, at: World) -> impl Iterator<Item = usize> {
        let (column, row) = self.cell_of(at);
        (row - 1..=row + 1)
            .flat_map(move |r| (column - 1..=column + 1).map(move |c| (c, r)))
            .filter_map(|cell| self.first.get(&cell).copied())
            .flat_map(|first| std::iter::successors(Some(first), |&node| self.next[node]))
    }
}

/// Mixes the two numbers of a cell. They come from the map, not from anyone who
/// could pick them to collide, and the default hasher takes most of the time.
#[derive(Default)]
struct CellHasher(u64);

impl Hasher for CellHasher {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(23) ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }

    fn write_i64(&mut self, value: i64) {
        self.write_u64(value as u64);
    }
}

/// Merge the nodes of `current` whose markers would overlap on `level`, until
/// none do. No marker is wider than `widest`.
fn merge_level(nodes: &mut Vec<Node>, current: &mut Vec<usize>, level: usize, widest: f64) {
    let scale = scale_of(level);
    // Two markers overlap only within this distance, so a neighbour is in the
    // same cell or one beside it.
    let mut grid = Grid::new((2.0 * widest + MARKER_GAP) / scale, current.len());
    for &node in current.iter() {
        grid.insert(node, nodes[node].at);
    }
    let before = nodes.len();
    let mut merged = vec![false; before];
    // The most photos first: they claim their neighbours.
    let by_size = |nodes: &[Node], n: usize| (std::cmp::Reverse(nodes[n].photos), nodes[n].cover);
    let mut queue = current.clone();
    while !queue.is_empty() {
        queue.sort_unstable_by_key(|&n| by_size(nodes, n));
        // A merged marker is larger and may touch a neighbour it did not, so
        // each new one is looked at as well.
        let mut grown = Vec::new();
        for node in queue {
            if merged[node] {
                continue;
            }
            let at = nodes[node].at;
            let reach = nodes[node].radius + MARKER_GAP;
            let mut children = vec![node];
            children.extend(grid.around(at).filter(|&other| {
                let near = &nodes[other];
                let (dx, dy) = ((near.at.x - at.x) * scale, (near.at.y - at.y) * scale);
                let apart = reach + near.radius;
                dx * dx + dy * dy < apart * apart && other != node && !merged[other]
            }));
            if children.len() == 1 {
                continue;
            }
            // The grid gives neighbours in no order of their own.
            children[1..].sort_unstable_by_key(|&n| by_size(nodes, n));
            for &child in &children {
                merged[child] = true;
                nodes[child].coarsest = level + 1;
            }
            let parent = parent_of(nodes, children, level);
            grid.insert(nodes.len(), parent.at);
            grown.push(nodes.len());
            nodes.push(parent);
            merged.push(false);
        }
        queue = grown;
    }
    current.retain(|&n| !merged[n]);
    current.extend((before..nodes.len()).filter(|&n| !merged[n]));
}

fn parent_of(nodes: &[Node], children: Vec<usize>, level: usize) -> Node {
    let all = || children.iter().map(|&n| &nodes[n]);
    let first = &nodes[children[0]];
    let place = all()
        .skip(1)
        .fold(first, |a, b| if b.weight > a.weight { b } else { a });
    let photos = all().map(|n| n.photos).sum();
    Node {
        at: place.at,
        weight: place.weight,
        photos,
        radius: bubble_radius(photos),
        cover: all().map(|n| n.cover).min().unwrap_or(first.cover),
        min: World {
            x: all().map(|n| n.min.x).fold(f64::INFINITY, f64::min),
            y: all().map(|n| n.min.y).fold(f64::INFINITY, f64::min),
        },
        max: World {
            x: all().map(|n| n.max.x).fold(f64::NEG_INFINITY, f64::max),
            y: all().map(|n| n.max.y).fold(f64::NEG_INFINITY, f64::max),
        },
        coarsest: 0,
        finest: level,
        children,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::project;

    /// Photos in towns of different sizes over Europe, some on one spot.
    fn library(count: usize) -> Vec<World> {
        let towns = [
            (52.52, 13.40),
            (48.14, 11.58),
            (48.86, 2.35),
            (41.90, 12.50),
            (38.72, -9.14),
        ];
        (0..count)
            .map(|i| {
                let (latitude, longitude) = towns[(i * i) % towns.len()];
                let f = (i / 3) as f64;
                project(
                    latitude + (f * 12.9898).sin() * 0.05,
                    longitude + (f * 78.233).cos() * 0.08,
                )
            })
            .collect()
    }

    fn scales() -> impl Iterator<Item = f64> {
        (0..90).map(|step| 200.0 * (f64::from(step) / 4.0).exp2())
    }

    #[test]
    fn every_scale_shows_every_photo_once() {
        let points = library(900);
        let index = MarkerIndex::new(&points);
        for scale in scales() {
            let mut shown: Vec<u32> = index
                .at_scale(scale)
                .flat_map(|marker| {
                    let photos = index.photos(marker);
                    assert_eq!(photos.len(), marker.photos());
                    assert_eq!(photos[0], marker.cover);
                    photos
                })
                .collect();
            shown.sort_unstable();
            assert_eq!(shown, (0..900).collect::<Vec<u32>>(), "at {scale}");
        }
    }

    #[test]
    fn no_two_markers_overlap() {
        let index = MarkerIndex::new(&library(600));
        for scale in scales().filter(|scale| *scale >= BASE_SCALE) {
            let markers: Vec<&Marker> = index.at_scale(scale).collect();
            for (i, a) in markers.iter().enumerate() {
                for b in &markers[..i] {
                    let distance = (a.at.x - b.at.x).hypot(a.at.y - b.at.y) * scale;
                    assert!(distance >= a.radius() + b.radius(), "at {scale}");
                }
            }
        }
    }

    #[test]
    fn a_marker_parts_only_into_its_own_photos() {
        let index = MarkerIndex::new(&library(400));
        let scales: Vec<f64> = scales().collect();
        for pair in scales.windows(2) {
            for small in index.at_scale(pair[1]) {
                let holders = index
                    .at_scale(pair[0])
                    .filter(|m| m.start <= small.start && small.end <= m.end)
                    .count();
                assert_eq!(holders, 1);
            }
        }
    }

    #[test]
    fn a_marker_says_where_it_parts() {
        let index = MarkerIndex::new(&library(300));
        let marker = *index.at_scale(300.0).next().unwrap();
        let scale = index.parts_at(&marker).unwrap();
        assert!(index.at_scale(scale * 0.99).any(|m| *m == marker));
        assert!(index.at_scale(scale * 1.01).all(|m| *m != marker));

        let spot = project(49.0069, 8.4037);
        let index = MarkerIndex::new(&[spot, spot]);
        let marker = *index.at_scale(1e12).next().unwrap();
        assert_eq!(marker.photos(), 2);
        assert_eq!(index.parts_at(&marker), None);
    }

    #[test]
    fn a_marker_sits_where_photos_were_taken() {
        let points = library(500);
        let index = MarkerIndex::new(&points);
        for scale in scales() {
            for marker in index.at_scale(scale) {
                assert!(points.contains(&marker.at));
                assert!(marker.min.x <= marker.at.x && marker.at.x <= marker.max.x);
                assert!(marker.min.y <= marker.at.y && marker.at.y <= marker.max.y);
            }
        }
    }

    #[test]
    fn no_photos_and_bad_positions_give_no_markers() {
        assert!(MarkerIndex::new(&[]).is_empty());
        assert!(MarkerIndex::new(&[]).at_scale(1000.0).next().is_none());
        let bad = World {
            x: f64::NAN,
            y: 0.5,
        };
        assert!(MarkerIndex::new(&[bad]).at_scale(1000.0).next().is_none());
        let index = MarkerIndex::new(&[project(1.0, 1.0)]);
        assert_eq!(index.at_scale(f64::NAN).count(), 1);
    }

    /// A guard against a build that grows with the square of the library,
    /// which would take minutes here. This one takes well under a second of
    /// processor time, or a few unoptimized, and the machine may be busy.
    #[test]
    fn a_large_library_is_grouped_quickly() {
        let started = std::time::Instant::now();
        let index = MarkerIndex::new(&library(20_000));
        assert!(!index.is_empty());
        assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
    }
}
