//! A review is local to one batch. Approvals, flags and edits never replace originals.
use crate::{
    batch::{self, Item, Manifest, write_new},
    brush::Editor,
    hub,
    imaging::{self, Geometry},
    preset::Format,
};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mark {
    #[default]
    Pending,
    Approved,
    Flagged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edit {
    pub revision: u128,
    pub geometry: Geometry,
    pub cutout_sha256: String,
    pub export_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Decision {
    pub index: usize,
    pub source_sha256: String,
    pub mark: Mark,
    pub edit: Option<Edit>,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub item: Item,
    pub mark: Mark,
    pub edit: Option<Edit>,
}
impl From<Item> for Entry {
    fn from(item: Item) -> Self {
        Self {
            item,
            mark: Mark::Pending,
            edit: None,
        }
    }
}

impl Entry {
    pub fn geometry(&self) -> Option<&Geometry> {
        self.edit
            .as_ref()
            .map(|e| &e.geometry)
            .or(self.item.geometry.as_ref())
    }
    pub fn warning(&self) -> bool {
        self.geometry().is_some_and(|g| !g.warnings.is_empty())
    }
    fn revision(&self, folder: &Path) -> PathBuf {
        folder.join(format!(
            "edit-{}-{}",
            self.item.index,
            self.edit.as_ref().map_or(0, |e| e.revision)
        ))
    }
    pub fn cutout(&self, folder: &Path) -> Option<PathBuf> {
        if self.item.error.is_some() {
            return None;
        }
        if self.edit.is_some() {
            Some(self.revision(folder).join("cutout.png"))
        } else {
            self.item.cutout.as_ref().map(|p| folder.join(p))
        }
    }
    pub fn export(&self, folder: &Path) -> Option<PathBuf> {
        if self.item.error.is_some() {
            return None;
        }
        let name = self.item.export.as_ref()?;
        if self.edit.is_some() {
            Some(self.revision(folder).join(name.file_name()?))
        } else {
            Some(folder.join(name))
        }
    }
    fn export_hash(&self) -> Option<&str> {
        self.edit
            .as_ref()
            .map(|edit| edit.export_sha256.as_str())
            .or(self.item.export_sha256.as_deref())
    }
    pub fn editor(&self, folder: &Path, job: &Manifest) -> Result<Editor> {
        let input = &self.item.input.path;
        let cutout = self.cutout(folder).context("No saved cutout")?;
        let expected = self
            .edit
            .as_ref()
            .map(|e| &e.cutout_sha256)
            .or(self.item.cutout_sha256.as_ref());
        ensure!(
            expected == Some(&hub::digest(&cutout)?),
            "Cutout has been changed outside the app"
        );
        ensure!(
            job.hashes.get(self.item.index).and_then(Option::as_ref) == Some(&hub::digest(input)?),
            "The original file has changed. Start another batch to edit it."
        );
        Editor::new(
            imaging::read_image(input)?.into_rgba8(),
            &imaging::read_image(&cutout)?.into_rgba8(),
        )
    }
    pub fn decide(&mut self, folder: &Path, mark: Mark, edit: Option<Edit>) -> Result<()> {
        let source_sha256 = self
            .item
            .export_sha256
            .clone()
            .context("No completed export to review")?;
        let decision = Decision {
            index: self.item.index,
            source_sha256,
            mark,
            edit,
        };
        let path = folder.join("review.jsonl");
        if path.try_exists()? {
            ensure!(fs::symlink_metadata(&path)?.is_file(), "Invalid review log");
        }
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(path)?;
        file.try_lock()
            .context("Another window is saving a decision")?;
        writeln!(file, "{}", serde_json::to_string(&decision)?)?;
        file.sync_data()?;
        self.mark = decision.mark;
        self.edit = decision.edit;
        Ok(())
    }
    pub fn correct(&mut self, folder: &Path, job: &Manifest, photo: &RgbaImage) -> Result<()> {
        let (result, geometry) = imaging::normalize(photo, &job.preset)?;
        let revision = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_micros();
        let dir = folder.join(format!("edit-{}-{revision}", self.item.index));
        fs::create_dir(&dir)?;
        let a = dir.join("cutout.png");
        let b = dir.join(
            self.item
                .export
                .as_deref()
                .and_then(Path::file_name)
                .context("No export")?,
        );
        write_new(&a, |f| imaging::encode(photo, Format::Png, 100, f))?;
        write_new(&b, |f| {
            imaging::encode(&result, job.preset.format, job.preset.quality, f)
        })?;
        let edit = Edit {
            revision,
            geometry,
            cutout_sha256: hub::digest(&a)?,
            export_sha256: hub::digest(&b)?,
        };
        self.decide(folder, Mark::Pending, Some(edit))
    }
}

pub fn open(folder: &Path) -> Result<(Manifest, Vec<Entry>)> {
    let job: Manifest = serde_json::from_reader(
        File::open(folder.join("luxor-job.json")).context("Pick a Luxor batch folder")?,
    )?;
    job.preset.bounds()?;
    ensure!(
        job.inputs.len() == job.hashes.len(),
        "Invalid batch manifest"
    );
    let mut items: BTreeMap<usize, Entry> = batch::read_report(folder, &job, false)?
        .into_iter()
        .map(|(i, row)| (i, row.into()))
        .collect();
    let path = folder.join("review.jsonl");
    if path.try_exists()? {
        ensure!(fs::symlink_metadata(&path)?.is_file(), "Invalid review log");
        for line in BufReader::new(File::open(path)?).lines() {
            let change: Decision = serde_json::from_str(&line?)?;
            if let Some(row) = items.get_mut(&change.index)
                && row.item.export_sha256.as_ref() == Some(&change.source_sha256)
            {
                row.mark = change.mark;
                row.edit = change.edit;
            }
        }
    }
    Ok((job, items.into_values().collect()))
}

/// Make a shareable folder without source paths, weights or unapproved photos.
pub fn export_approved(folder: &Path, entries: &[Entry], parent: &Path) -> Result<PathBuf> {
    let selected: Vec<_> = entries
        .iter()
        .filter(|i| i.mark == Mark::Approved)
        .collect();
    ensure!(!selected.is_empty(), "Approve at least one photo first");
    let dest = batch::unique_dir(parent)?;
    let mut summary = Vec::new();
    for row in selected {
        let src = row.export(folder).context("Missing approved result")?;
        ensure!(
            fs::symlink_metadata(&src)?.is_file(),
            "Expected a regular image file"
        );
        let name = src.file_name().context("Missing image name")?;
        let target = dest.join(name);
        let hash = row.export_hash().context("Missing image checksum")?;
        write_new(&target, |file| {
            std::io::copy(&mut File::open(&src)?, file)?;
            ensure!(
                hub::digest(&src)? == hash,
                "Approved file changed: {}",
                src.display()
            );
            Ok(())
        })?;
        ensure!(hub::digest(&target)? == hash, "Export verification failed");
        summary.push(
            serde_json::json!({"image":name.to_string_lossy(),"listing":row.item.input.listing,
            "other_listings":row.item.input.other_listings,
            "corrected":row.edit.is_some(),"sha256":hash}),
        );
    }
    write_new(&dest.join("approved.json"), |f| {
        Ok(serde_json::to_writer_pretty(f, &summary)?)
    })?;
    Ok(dest)
}
