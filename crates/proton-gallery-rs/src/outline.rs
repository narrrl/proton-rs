//! The outline of a whole view: every item's identity, time and shape, in
//! display order, without the full records.
//!
//! The grid plans its rows from the outline once, so its layout only changes
//! when the outline does: when media is added or removed. The records behind
//! the visible rows are read separately with [`Catalog::assets_by_key`].

use rusqlite::params_from_iter;
use rusqlite::types::Value;

use crate::catalog::Catalog;
use crate::model::*;
use crate::phone::VISIBLE;
use crate::{Error, Result};

/// The most items one outline holds. Far above any real library, and it bounds
/// the memory an outline can take (about 100 bytes an item).
pub const OUTLINE_MAX: usize = 1_000_000;

/// One item of an outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    pub key: AssetKey,
    pub sort_time: i64,
    /// The media's size in pixels, when known; 0 when not.
    pub width: u32,
    pub height: u32,
}

/// Which media of a view an outline keeps. The default keeps everything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutlineFilter {
    pub kind: KindFilter,
    pub storage: StorageFilter,
    /// Only Proton favorites and favorites of the phone's own gallery.
    pub favorites: bool,
}

impl OutlineFilter {
    pub fn favorites(favorites: bool) -> Self {
        Self {
            favorites,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The kind of media an outline keeps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KindFilter {
    #[default]
    Any,
    Photos,
    Videos,
    /// Images named like a screenshot (`Screenshot…`).
    Screenshots,
    /// Media at least twice as wide as tall, or twice as tall as wide. Media
    /// of unknown shape is left out.
    Panoramas,
}

/// Where the media of a Photos timeline is kept. Other views hold only one
/// kind of source and ignore it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StorageFilter {
    #[default]
    Any,
    /// Phone media that Proton holds no copy of yet.
    PhoneOnly,
    /// Media Proton holds.
    InProton,
}

impl Catalog {
    /// The Photos timeline in the order of [`Catalog::timeline_window`].
    pub async fn timeline_outline(
        &self,
        photos: Option<SourceId>,
        account: Option<AccountId>,
    ) -> Result<Vec<OutlineEntry>> {
        self.timeline_outline_matching(photos, account, OutlineFilter::default())
            .await
    }

    pub async fn timeline_favorites_outline(
        &self,
        photos: Option<SourceId>,
        account: Option<AccountId>,
    ) -> Result<Vec<OutlineEntry>> {
        self.timeline_outline_matching(photos, account, OutlineFilter::favorites(true))
            .await
    }

    /// The Photos timeline, only the media `filter` keeps.
    pub async fn timeline_outline_matching(
        &self,
        photos: Option<SourceId>,
        account: Option<AccountId>,
        filter: OutlineFilter,
    ) -> Result<Vec<OutlineEntry>> {
        let sql = timeline_sql(&filter);
        let values = vec![
            photos.map_or(Value::Null, |s| s.as_str().to_owned().into()),
            account.map_or(Value::Null, |a| a.as_str().to_owned().into()),
            ((OUTLINE_MAX + 1) as i64).into(),
        ];
        self.run(move |conn| read(conn, &sql, values)).await
    }

    /// One source in `order`, as [`Catalog::window_ordered`] pages it.
    pub async fn source_outline(
        &self,
        source: SourceId,
        order: SortOrder,
    ) -> Result<Vec<OutlineEntry>> {
        self.source_outline_filtered(source, order, OutlineFilter::default(), false)
            .await
    }

    pub async fn source_favorites_outline(
        &self,
        source: SourceId,
        order: SortOrder,
    ) -> Result<Vec<OutlineEntry>> {
        self.source_outline_filtered(source, order, OutlineFilter::favorites(true), false)
            .await
    }

    pub async fn visible_source_outline(
        &self,
        source: SourceId,
        order: SortOrder,
        favorites: bool,
    ) -> Result<Vec<OutlineEntry>> {
        self.source_outline_filtered(source, order, OutlineFilter::favorites(favorites), true)
            .await
    }

    /// One source in `order`, only the media `filter` keeps; with
    /// `only_visible`, without media of hidden albums.
    pub async fn source_outline_matching(
        &self,
        source: SourceId,
        order: SortOrder,
        filter: OutlineFilter,
        only_visible: bool,
    ) -> Result<Vec<OutlineEntry>> {
        self.source_outline_filtered(source, order, filter, only_visible)
            .await
    }

    async fn source_outline_filtered(
        &self,
        source: SourceId,
        order: SortOrder,
        filter: OutlineFilter,
        only_visible: bool,
    ) -> Result<Vec<OutlineEntry>> {
        let filter = filter_clause(&filter, false);
        let (hidden, visibility) = if only_visible {
            (
                crate::library::HIDDEN_SOURCES,
                crate::library::VISIBLE_MEMBERSHIP,
            )
        } else {
            ("", "")
        };
        let first = if order.by_name() {
            "sort_name"
        } else {
            "sort_time"
        };
        let direction = if order.ascending() { "ASC" } else { "DESC" };
        let sql = format!(
            "{hidden} SELECT m.account,m.volume,m.node,m.sort_time,s.width,s.height FROM memberships m
             LEFT JOIN media_shapes s ON (s.account,s.volume,s.node)=(m.account,m.volume,m.node)
             WHERE m.source=?1 {filter} {visibility}
             ORDER BY m.{first} {direction},m.account {direction},m.volume {direction},m.node {direction} LIMIT ?2"
        );
        let values = vec![
            source.as_str().to_owned().into(),
            ((OUTLINE_MAX + 1) as i64).into(),
        ];
        self.run(move |conn| read(conn, &sql, values)).await
    }
}

/// The query of the Photos timeline: ?1 is the Photos source, ?2 the account,
/// ?3 the limit.
///
/// Proton's photos and the phone's are read as two lists, each in the order of
/// its index, and merged. One query over both would have to sort them all.
fn timeline_sql(filter: &OutlineFilter) -> String {
    let filter = filter_clause(filter, true);
    let part = |source: &str| {
        format!(
            "SELECT m.account,m.volume,m.node,m.sort_time,s.width,s.height FROM memberships m
             LEFT JOIN media_shapes s ON (s.account,s.volume,s.node)=(m.account,m.volume,m.node)
             WHERE {source} AND ({VISIBLE}) {filter}"
        )
    };
    format!(
        "{} UNION ALL {} ORDER BY 4 DESC,1 DESC,2 DESC,3 DESC LIMIT ?3",
        part("m.source=?1"),
        part("m.source='phone' AND m.source IS NOT ?1"),
    )
}

/// The SQL conditions of `filter` over membership `m` and shape `s`. Only
/// fixed text, never a value from outside. `timeline` allows the storage
/// filter, which only the Photos timeline mixes.
fn filter_clause(filter: &OutlineFilter, timeline: bool) -> String {
    let mut asset = Vec::new();
    if filter.favorites {
        asset.push("json_extract(a.payload,'$.favorite')=1");
    }
    match filter.kind {
        KindFilter::Any | KindFilter::Panoramas => {}
        KindFilter::Photos => asset.push("json_extract(a.payload,'$.kind')='image'"),
        KindFilter::Videos => asset.push("json_extract(a.payload,'$.kind')='video'"),
        // LIKE ignores ASCII case.
        KindFilter::Screenshots => asset.push(
            "json_extract(a.payload,'$.kind')='image' AND json_extract(a.payload,'$.name') LIKE 'screenshot%'",
        ),
    }
    let mut clause = String::new();
    if !asset.is_empty() {
        clause.push_str(
            " AND EXISTS(SELECT 1 FROM assets a WHERE (a.account,a.volume,a.node)=(m.account,m.volume,m.node) AND ",
        );
        clause.push_str(&asset.join(" AND "));
        clause.push(')');
    }
    if filter.kind == KindFilter::Panoramas {
        clause.push_str(" AND (s.width>=2*s.height OR s.height>=2*s.width)");
    }
    if timeline {
        match filter.storage {
            StorageFilter::Any => {}
            StorageFilter::PhoneOnly => clause.push_str(" AND m.source='phone'"),
            StorageFilter::InProton => clause.push_str(" AND m.source<>'phone'"),
        }
    }
    clause
}

fn read(
    conn: &mut rusqlite::Connection,
    sql: &str,
    values: Vec<Value>,
) -> Result<Vec<OutlineEntry>> {
    let mut query = conn.prepare_cached(sql)?;
    let rows = query.query_map(params_from_iter(values), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<i64>>(4)?,
            r.get::<_, Option<i64>>(5)?,
        ))
    })?;
    let mut entries = Vec::new();
    for row in rows {
        let (account, volume, node, sort_time, width, height) = row?;
        if entries.len() == OUTLINE_MAX {
            return Err(Error::Invalid("the view has too many items".into()));
        }
        let size = |v: Option<i64>| v.and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
        let (width, height) = (size(width), size(height));
        let known = width > 0 && height > 0;
        entries.push(OutlineEntry {
            key: AssetKey {
                account: AccountId::new(account)?,
                volume: VolumeId::new(volume)?,
                node: NodeId::new(node)?,
            },
            sort_time,
            width: if known { width } else { 0 },
            height: if known { height } else { 0 },
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Catalog;

    /// Sorting the whole library cost more than reading it.
    #[tokio::test]
    async fn the_timeline_is_read_in_order_and_not_sorted() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(dir.path().join("catalog.db")).await.unwrap();
        for favorites in [false, true] {
            let sql = timeline_sql(&OutlineFilter::favorites(favorites));
            let plan = catalog
                .run(move |conn| {
                    let mut plan = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let steps = plan.query_map(["photos", "account", "10"], |r| r.get(3))?;
                    Ok(steps.collect::<std::result::Result<Vec<String>, _>>()?)
                })
                .await
                .unwrap();
            assert!(!plan.iter().any(|s| s.contains("TEMP B-TREE")), "{plan:?}");
        }
    }
}
