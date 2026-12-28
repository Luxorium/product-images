//! Changes remain visible across automatic refreshes until the user clears them.
//! Only file hashes, hashed placement identifiers and gallery order go on disk.
use super::work::Photo;
use crate::{app_data, hub, shopify::Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Change {
    Added,
    Replaced,
    Moved,
}

impl Change {
    pub fn label(self) -> &'static str {
        match self {
            Self::Added => "New listing photo",
            Self::Replaced => "Image file changed",
            Self::Moved => "Gallery position changed",
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Changes {
    pub added: usize,
    pub replaced: usize,
    pub moved: usize,
    pub removed: usize,
    pub unavailable: usize,
    pub has_baseline: bool,
}

#[derive(Serialize, Deserialize)]
struct Version {
    sha256: String,
    position: usize,
    first_photo: bool,
}

type Snapshot = BTreeMap<String, Version>;

fn file(store: &Store) -> Result<PathBuf> {
    let name = if store.admin() { "admin" } else { "published" };
    Ok(app_data()?
        .join("shopify")
        .join(store.domain())
        .join(format!("{name}-comparison.json")))
}

fn write(path: &Path, rows: &[Photo], replace: bool) -> Result<()> {
    let mut data = Snapshot::new();
    for photo in rows {
        let row = photo.listing.as_ref().context("Missing Shopify listing")?;
        let sha256 = photo
            .input
            .as_ref()
            .and_then(|i| i.source_sha256.clone())
            .context("Sync all photos before clearing changes")?;
        ensure!(photo.eligible(), "Sync all photos before clearing changes");
        data.insert(
            hub::hex(row.key().as_bytes()),
            Version {
                sha256,
                position: row.position,
                first_photo: row.first_photo,
            },
        );
    }
    let dir = path.parent().context("Missing Shopify cache directory")?;
    crate::create_private_dir(dir, true)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut tmp, &data)?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

impl Changes {
    pub fn count(&self) -> usize {
        self.added + self.replaced + self.moved
    }

    pub fn sync(store: &Store, rows: &mut [Photo]) -> Result<Self> {
        Self::compare(&file(store)?, rows)
    }

    pub fn acknowledge(store: &Store, rows: &mut [Photo]) -> Result<Self> {
        write(&file(store)?, rows, true)?;
        for photo in rows {
            photo.change = None;
        }
        Ok(Self {
            has_baseline: true,
            ..Self::default()
        })
    }

    fn compare(path: &Path, rows: &mut [Photo]) -> Result<Self> {
        let mut counts = Self {
            unavailable: rows.iter().filter(|r| !r.eligible()).count(),
            ..Self::default()
        };
        if !path.try_exists()? {
            if counts.unavailable == 0 {
                write(path, rows, false)?;
                counts.has_baseline = true;
            }
            return Ok(counts);
        }
        ensure!(
            fs::symlink_metadata(path)?.is_file(),
            "Invalid Shopify comparison file"
        );
        let mut saved: Snapshot = serde_json::from_slice(&fs::read(path)?).context(
            "Cannot read Shopify comparison. Clear changes after a full sync to start again.",
        )?;
        counts.has_baseline = true;
        for photo in rows {
            let row = photo.listing.as_ref().context("Missing Shopify listing")?;
            let prior = saved.remove(&hub::hex(row.key().as_bytes()));
            let current = photo
                .input
                .as_ref()
                .and_then(|i| i.source_sha256.as_deref());
            photo.change = match (prior, current) {
                (_, None) => None,
                (None, Some(_)) => {
                    counts.added += 1;
                    Some(Change::Added)
                }
                (Some(v), Some(hash)) if hash != v.sha256 => {
                    counts.replaced += 1;
                    Some(Change::Replaced)
                }
                (Some(v), Some(_))
                    if v.position != row.position || v.first_photo != row.first_photo =>
                {
                    counts.moved += 1;
                    Some(Change::Moved)
                }
                _ => None,
            };
        }
        counts.removed = saved.len();
        Ok(counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audit::{Audit, Inspection, Status},
        batch::Input,
        shopify::Listing,
    };

    fn photo(id: usize, version: &str, pos: usize) -> Photo {
        let mut input = Input::local(PathBuf::from("private-path"));
        input.source_sha256 = Some(hub::hex(version.as_bytes()));
        Photo {
            input: Some(input),
            listing: Some(Listing {
                product_id: "private-product".into(),
                media_id: format!("media-{id}"),
                title: "private-title".into(),
                handle: "private-handle".into(),
                position: pos,
                first_photo: pos == 1,
                uses: 1,
                revision: "updated".into(),
                url: Some("private-url".into()),
            }),
            inspection: Some(Inspection {
                dimensions: [10, 10],
                format: "png".into(),
                bounds: Some([1, 1, 9, 9]),
                transparency: true,
                solid: None,
            }),
            audit: Audit {
                status: Status::NeedsWork,
                reasons: vec![],
            },
            selected: false,
            change: None,
        }
    }

    #[test]
    fn refresh_does_not_forget_changes_or_expose_store_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("saved.json");
        let mut rows = vec![
            photo(1, "a", 1),
            photo(2, "b", 2),
            photo(3, "c", 3),
            photo(4, "d", 4),
            photo(5, "e", 5),
        ];
        rows[4].input = None;
        assert!(!Changes::compare(&p, &mut rows).unwrap().has_baseline);
        assert!(!p.exists());
        rows[4] = photo(5, "e", 5);
        assert!(Changes::compare(&p, &mut rows).unwrap().has_baseline);
        let first = fs::read_to_string(&p).unwrap();
        assert!(!first.contains("private-") && !first.contains("media-"));
        rows[1] = photo(2, "new bytes", 2);
        rows[2] = photo(3, "c", 4);
        rows[3] = photo(6, "a", 3);
        rows[4].input = None;
        for _ in 0..2 {
            let diff = Changes::compare(&p, &mut rows).unwrap();
            assert_eq!(
                (
                    diff.added,
                    diff.replaced,
                    diff.moved,
                    diff.removed,
                    diff.unavailable
                ),
                (1, 1, 1, 1, 1)
            );
            assert_eq!(
                rows.iter().map(|p| p.change).collect::<Vec<_>>(),
                [
                    None,
                    Some(Change::Replaced),
                    Some(Change::Moved),
                    Some(Change::Added),
                    None
                ]
            );
        }
        assert!(write(&p, &rows, true).is_err());
        assert_eq!(first, fs::read_to_string(&p).unwrap());
        rows[4] = photo(5, "e", 5);
        write(&p, &rows, true).unwrap();
        let diff = Changes::compare(&p, &mut rows).unwrap();
        assert_eq!(diff.count() + diff.removed, 0);
        assert!(rows.iter().all(|r| r.change.is_none()));
    }
}
