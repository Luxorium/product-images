//! A review is local to one batch. Approvals, flags and edits never replace originals.
use crate::{
    batch::{self, Item, Manifest, MaskSource, lock, regular_file, write_new},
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
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub item: Item,
    pub mark: Mark,
    pub edit: Option<Edit>,
    pub interrupted: bool,
    // Offset at which this view last knew the state of this particular row.
    seen: u64,
}
impl From<Item> for Entry {
    fn from(item: Item) -> Self {
        Self {
            item,
            mark: Mark::Pending,
            edit: None,
            interrupted: false,
            seen: 0,
        }
    }
}

impl Entry {
    #[cfg(feature = "desktop")]
    pub(crate) fn source_hash<'a>(&'a self, job: Option<&'a Manifest>) -> Option<&'a str> {
        job.and_then(|m| m.hashes.get(self.item.index))
            .and_then(Option::as_deref)
            .or(self.item.input.source_sha256.as_deref())
    }
    pub fn geometry(&self) -> Option<&Geometry> {
        self.edit
            .as_ref()
            .map(|e| &e.geometry)
            .or(self.item.geometry.as_ref())
    }
    pub fn warning(&self) -> bool {
        self.geometry().is_some_and(|g| !g.warnings.is_empty())
    }
    pub fn mask_warning(&self) -> bool {
        self.geometry().is_some_and(|g| !g.mask_issues.is_empty())
    }
    pub fn inferred(&self) -> bool {
        self.item.mask_source.is_some_and(MaskSource::inferred)
    }
    pub fn edited(&self) -> bool {
        self.edit.is_some() || self.item.mask_source == Some(MaskSource::Manual)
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
    pub(crate) fn export_hash(&self) -> Option<&str> {
        self.edit
            .as_ref()
            .map(|edit| edit.export_sha256.as_str())
            .or(self.item.export_sha256.as_deref())
    }
    fn check_approval(&self, folder: &Path) -> Result<()> {
        let path = self.export(folder).context("No saved result")?;
        ensure!(
            fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
                && self.export_hash() == Some(hub::digest(&path)?.as_str()),
            "Missing or changed result: {}. Reopen the batch and check the file before approval.",
            path.display()
        );
        Ok(())
    }
    /// A retry with different settings starts from the exact input used by
    /// this batch. A reused cutout is itself the input to its later batch.
    pub fn original(&self, job: &Manifest) -> Result<batch::Input> {
        let mut input = self.item.input.clone();
        ensure!(
            job.inputs.get(self.item.index) == Some(&input),
            "The photo is from another batch"
        );
        let expected = job
            .hashes
            .get(self.item.index)
            .and_then(Option::as_ref)
            .context("The source was unreadable. Add the corrected file to the catalog instead.")?;
        ensure!(
            input
                .source_sha256
                .as_ref()
                .is_none_or(|hash| hash == expected),
            "The original differs from the inspected file. Sync or add the photo again."
        );
        input.source_sha256 = Some(expected.clone());
        Ok(input)
    }
    pub fn reuse(&self, folder: &Path) -> Result<batch::Input> {
        let mut input = self.item.input.clone();
        input.path = self.cutout(folder).context("No saved cutout")?;
        input.source_sha256 = Some(
            self.edit
                .as_ref()
                .map(|e| &e.cutout_sha256)
                .or(self.item.cutout_sha256.as_ref())
                .context("Missing cutout checksum")?
                .clone(),
        );
        Ok(input)
    }
    pub fn editor(&self, folder: &Path, job: &Manifest) -> Result<Editor> {
        self.original(job)?;
        let original = batch::source(job, self.item.index)?;
        if self.item.error.is_some() {
            return Ok(Editor::blank(original));
        }
        let cutout = self.reuse(folder)?;
        let bytes = imaging::read_bytes(&cutout.path)?;
        ensure!(
            cutout.source_sha256 == Some(hub::hex(&bytes)),
            "Cutout has been changed outside the app"
        );
        let mask = imaging::decode(&bytes)?.into_rgba8();
        drop(bytes);
        Editor::new(original, &mask)
    }
    pub fn decide(&mut self, folder: &Path, mark: Mark, edit: Option<Edit>) -> Result<()> {
        if mark == Mark::Approved {
            ensure!(
                edit.as_ref().map(|v| (v.revision, &v.export_sha256))
                    == self.edit.as_ref().map(|v| (v.revision, &v.export_sha256)),
                "Review the current revision before approving it."
            );
            self.check_approval(folder)?;
        }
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
            interrupted: false,
        };
        let _guard = lock(folder)?;
        let path = log_path(folder)?;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .truncate(false)
            .create(true)
            .open(path)?;
        ensure!(
            file.metadata()?.len() >= self.seen,
            "Review log changed. Reopen the batch."
        );
        file.seek(SeekFrom::Start(self.seen))?;
        // A second window can review other photos. It cannot silently replace
        // an edit, an approval or a flag for the photo currently on screen.
        let mut newer = BufReader::new(&mut file);
        let mut line = Vec::new();
        while newer.read_until(b'\n', &mut line)? != 0 {
            ensure!(
                line.ends_with(b"\n"),
                "Interrupted review. Reopen the batch to recover it."
            );
            let other: Decision = serde_json::from_slice(&line).context("Invalid review log")?;
            ensure!(
                other.index != decision.index,
                "This photo was reviewed in another window. Reopen the batch first."
            );
            line.clear();
        }
        let mut record = serde_json::to_vec(&decision)?;
        record.push(b'\n');
        file.write_all(&record)?;
        file.sync_data()?;
        self.seen = file.stream_position()?;
        self.mark = decision.mark;
        self.edit = decision.edit;
        self.interrupted = false;
        Ok(())
    }
    pub fn correct(&mut self, folder: &Path, job: &Manifest, photo: &RgbaImage) -> Result<()> {
        self.original(job)?;
        if self.item.error.is_some() {
            self.item = batch::manual(folder, job, self.item.index, photo)?;
            return Ok(());
        }
        Editor::verify(&batch::source(job, self.item.index)?, photo)?;
        let (result, mut geometry) = imaging::normalize(photo, &job.preset)?;
        geometry.check_mask(
            photo,
            self.item.mask_source.map_or_else(
                || job.model.device.is_some() || job.options.adapter.is_some(),
                |s| s.inferred() || s == MaskSource::Manual,
            ),
        );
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

fn log_path(folder: &Path) -> Result<PathBuf> {
    let path = folder.join("review.jsonl");
    regular_file(&path)?;
    Ok(path)
}

/// The last append might have been an *unapproval*. Keep the exact fragment
/// and require another decision for the affected image. If the interrupted
/// record ended before its index was complete, recheck all approvals.
fn recover(
    folder: &Path,
    items: &mut BTreeMap<usize, Entry>,
    prefix: &[u8],
    tail: &[u8],
) -> Result<()> {
    let mut next = tempfile::NamedTempFile::new_in(folder)?;
    next.write_all(prefix)?;
    let mut backup = tempfile::Builder::new()
        .prefix("incomplete-review-")
        .suffix(".txt")
        .tempfile_in(folder)?;
    backup.write_all(tail)?;
    backup.as_file().sync_all()?;
    backup.keep()?;
    let index = tail
        .strip_prefix(b"{\"index\":")
        .and_then(|s| s.iter().position(|&b| b == b',').map(|end| &s[..end]))
        .and_then(|s| serde_json::from_slice::<usize>(s).ok())
        .filter(|n| items.get(n).is_some_and(|e| e.item.export_sha256.is_some()));
    for (&n, row) in items {
        if !index.map_or(row.mark == Mark::Approved, |id| id == n) {
            continue;
        }
        if row.mark == Mark::Approved {
            row.mark = Mark::Pending;
        }
        row.interrupted = true;
        let reset = Decision {
            index: n,
            source_sha256: row
                .item
                .export_sha256
                .clone()
                .context("Missing export checksum")?,
            mark: row.mark,
            edit: row.edit.clone(),
            interrupted: true,
        };
        serde_json::to_writer(&mut next, &reset)?;
        next.write_all(b"\n")?;
    }
    next.as_file().sync_all()?;
    next.persist(folder.join("review.jsonl"))?;
    Ok(())
}

pub fn open(folder: &Path) -> Result<(Manifest, Vec<Entry>)> {
    ensure!(
        regular_file(&folder.join("luxor-job.json"))?,
        "Pick a Luxor batch folder"
    );
    let _guard = lock(folder)?;
    open_locked(folder, true)
}

fn open_locked(folder: &Path, allow_repair: bool) -> Result<(Manifest, Vec<Entry>)> {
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
    let path = log_path(folder)?;
    if path.try_exists()? {
        let data = fs::read(&path)?;
        for line in data.split_inclusive(|&b| b == b'\n') {
            let complete = line.ends_with(b"\n");
            let change: Decision = match serde_json::from_slice(line) {
                Ok(d) => d,
                Err(e) if !complete && e.is_eof() && allow_repair => {
                    recover(folder, &mut items, &data[..data.len()-line.len()], line)?;
                    break;
                }
                Err(e) => return Err(e).context("Damaged review log. Reopen the batch to recover an interrupted last decision. Preserve review.jsonl if the problem persists."),
            };
            if !complete {
                ensure!(
                    allow_repair,
                    "Interrupted review. Reopen the batch before exporting."
                );
                let mut f = OpenOptions::new().append(true).open(&path)?;
                f.write_all(b"\n")?;
                f.sync_data()?;
            }
            if let Some(row) = items.get_mut(&change.index)
                && row.item.error.is_none()
                && row.item.export_sha256.as_ref() == Some(&change.source_sha256)
            {
                row.mark = change.mark;
                row.edit = change.edit;
                row.interrupted = change.interrupted;
            }
        }
        let size = path.metadata()?.len();
        for row in items.values_mut() {
            row.seen = size;
        }
    }
    Ok((job, items.into_values().collect()))
}

/// Apply one explicit decision to a selection of pending results. A failure or
/// cancellation during verification leaves every previous decision intact.
pub fn decide_group(
    folder: &Path,
    selected: &[Entry],
    mark: Mark,
    mut proceed: impl FnMut(usize, usize) -> bool,
) -> Result<Vec<Entry>> {
    ensure!(
        !selected.is_empty() && mark != Mark::Pending,
        "Choose pending results to approve or flag"
    );
    let _guard = lock(folder)?;
    let (_, mut current) = open_locked(folder, false)?;
    let mut by_index: BTreeMap<_, _> = current.iter_mut().map(|r| (r.item.index, r)).collect();
    let path = log_path(folder)?;
    let mut next = tempfile::NamedTempFile::new_in(folder)?;
    if path.try_exists()? {
        std::io::copy(&mut File::open(&path)?, &mut next)?;
    }
    for (i, row) in selected.iter().enumerate() {
        ensure!(proceed(i, selected.len()), "Stopped");
        let now = by_index
            .remove(&row.item.index)
            .context("Missing or repeated result. Reopen the batch first.")?;
        ensure!(
            row.mark == Mark::Pending
                && now.mark == Mark::Pending
                && !row.interrupted
                && !now.interrupted
                && now.item.error.is_none()
                && now.item.input == row.item.input
                && now.export_hash() == row.export_hash()
                && now.export(folder) == row.export(folder),
            "A selected result needs individual review or has changed. Reopen the batch first."
        );
        if mark == Mark::Approved {
            now.check_approval(folder)?;
        }
        let decision = Decision {
            index: now.item.index,
            source_sha256: now
                .item
                .export_sha256
                .clone()
                .context("Missing export checksum")?,
            mark,
            edit: now.edit.clone(),
            interrupted: false,
        };
        serde_json::to_writer(&mut next, &decision)?;
        next.write_all(b"\n")?;
        now.mark = mark;
    }
    ensure!(proceed(selected.len(), selected.len()), "Stopped");
    next.as_file_mut().sync_all()?;
    let size = next.as_file().metadata()?.len();
    next.persist(path)?;
    for row in &mut current {
        row.seen = size;
    }
    Ok(current)
}

/// Make a shareable folder without source paths, weights or unapproved photos.
pub fn export_approved(folder: &Path, entries: &[Entry], parent: &Path) -> Result<PathBuf> {
    export_with_progress(folder, entries, parent, |_, _| true)
}

/// Cancelling before the last verification removes the unfinished copy and
/// leaves all previous exports and review decisions untouched.
pub fn export_with_progress(
    folder: &Path,
    entries: &[Entry],
    parent: &Path,
    mut proceed: impl FnMut(usize, usize) -> bool,
) -> Result<PathBuf> {
    let selected: Vec<_> = entries
        .iter()
        .filter(|i| i.mark == Mark::Approved)
        .collect();
    ensure!(!selected.is_empty(), "Approve at least one photo first");
    // Prevent a second window changing a decision during export. Always verify
    // the currently approved revision instead of trusting the gallery snapshot.
    let _guard = lock(folder)?;
    let (job, current) = open_locked(folder, false)?;
    ensure!(
        current.iter().filter(|r| r.mark == Mark::Approved).count() == selected.len(),
        "Approvals have changed. Reopen the batch before exporting."
    );
    let current: BTreeMap<_, _> = current.into_iter().map(|r| (r.item.index, r)).collect();
    for row in &selected {
        ensure!(
            current
                .get(&row.item.index)
                .is_some_and(|now| now.mark == Mark::Approved
                    && now.item.input == row.item.input
                    && now.export_hash() == row.export_hash()
                    && now.export(folder) == row.export(folder)),
            "Approvals have changed. Reopen the batch before exporting."
        );
    }
    crate::create_private_dir(parent, true)?;
    let stage = tempfile::Builder::new()
        .prefix("Luxor-")
        .tempdir_in(parent)?;
    let dest = stage.path();
    let mut summary = Vec::new();
    let total = selected.len();
    for (i, row) in selected.into_iter().enumerate() {
        ensure!(proceed(i, total), "Stopped");
        // A local CLI import has no catalog inspection. The manifest still
        // pins the bytes that produced this result, even if the source moved.
        let row = &current[&row.item.index];
        let source = row.original(&job)?;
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
        let placements: Vec<_> = row
            .item
            .input
            .placements
            .iter()
            .map(|p| {
                serde_json::json!({
                    "product_id":p.product_id,"media_id":p.media_id,"handle":p.handle,
                    "position":p.position,"first_photo":p.first_photo
                })
            })
            .collect();
        let mut record = serde_json::json!({"image":name.to_string_lossy(),"listing":row.item.input.listing,
            "other_listings":row.item.input.other_listings,
            "placements":placements,
            "source_sha256":source.source_sha256,
            "mask_source":row.item.mask_source,"corrected":row.edited(),"sha256":hash});
        if let Some(original) = source.shopify_sha256 {
            record["shopify_sha256"] = original.into();
        }
        summary.push(record);
    }
    write_new(&dest.join("approved.json"), |f| {
        Ok(serde_json::to_writer_pretty(f, &summary)?)
    })?;
    ensure!(proceed(total, total), "Stopped");
    Ok(stage.keep())
}
