//! Deterministic batches. Each output is committed without replacing an existing file.
use crate::{
    VERSION, hub,
    imaging::{self, Geometry},
    model::{Engine, Identity, Options},
    preset::{Format, Preset},
};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

pub fn discover(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut result = BTreeSet::new();
    for path in paths {
        let path = path
            .canonicalize()
            .with_context(|| format!("Cannot open {}", path.display()))?;
        if path.is_file() {
            result.insert(path);
            continue;
        }
        for child in WalkDir::new(&path)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| !e.file_type().is_dir() || !e.path().join("luxor-job.json").is_file())
        {
            let item = child?;
            if item.file_type().is_file()
                && item.path().extension().is_some_and(|ext| {
                    imaging::EXTENSIONS
                        .iter()
                        .any(|e| ext.eq_ignore_ascii_case(e))
                })
            {
                result.insert(item.into_path());
            }
        }
    }
    ensure!(
        !result.is_empty(),
        "No images were found. Pick a folder of photos or select image files."
    );
    Ok(result.into_iter().collect())
}

pub fn unique_dir(parent: &Path) -> Result<PathBuf> {
    let name = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis();
    let folder = parent.join(format!("Luxor-{name}"));
    crate::create_private_dir(parent, true)?;
    crate::create_private_dir(&folder, false)?;
    Ok(folder)
}

pub fn write_new(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = NamedTempFile::new_in(parent)?;
    write(tmp.as_file_mut())?;
    tmp.as_file_mut().sync_all()?;
    tmp.persist_noclobber(path).with_context(|| {
        format!(
            "Cannot create {} without overwriting another file",
            path.display()
        )
    })?;
    Ok(())
}

/// Return false only for an absent file. A dangling link is still a link.
pub(crate) fn regular_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) => {
            ensure!(
                info.is_file(),
                "Expected a regular file: {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Closing the file alone can leave an exclusive lock held by a duplicated
/// descriptor, for example while another thread is starting a child process.
pub(crate) struct BatchLock(File);

impl Drop for BatchLock {
    fn drop(&mut self) {
        // Close still releases the handle if the OS rejects an explicit unlock.
        let _ = self.0.unlock();
    }
}

/// Review, recovery and resume must all use the same lock. A copied batch
/// may lack the hidden file. Recreate it exclusively; never truncate anything.
pub(crate) fn lock(folder: &Path) -> Result<BatchLock> {
    let path = folder.join(".lock");
    let guard = if regular_file(&path)? {
        File::open(&path).context("Cannot open the batch lock")?
    } else {
        File::create_new(&path).context(
            "Cannot create the batch lock. Check folder permissions or reopen the batch.",
        )?
    };
    ensure!(guard.metadata()?.len() == 0, "Invalid batch lock");
    // Allow a short handoff between operations. Never wait indefinitely on
    // the UI thread or proceed without actually acquiring the exclusive lock.
    let mut delays = [1, 2, 4, 8, 16].into_iter();
    loop {
        match guard.try_lock() {
            Ok(()) => return Ok(BatchLock(guard)),
            Err(fs::TryLockError::WouldBlock) => match delays.next() {
                Some(ms) => thread::sleep(Duration::from_millis(ms)),
                None => bail!(
                    "Another window or process is using this batch. Try again when it finishes."
                ),
            },
            Err(fs::TryLockError::Error(e)) => {
                return Err(e).context("Cannot lock the batch folder");
            }
        }
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    #[test]
    fn a_duplicated_handle_does_not_extend_a_completed_operation() {
        let folder = tempfile::tempdir().unwrap();
        let first = lock(folder.path()).unwrap();
        let duplicate = first.0.try_clone().unwrap();
        assert!(lock(folder.path()).is_err());
        drop(first);
        let next = lock(folder.path()).unwrap();
        drop(duplicate);
        assert!(lock(folder.path()).is_err());
        drop(next);
        assert!(lock(folder.path()).is_ok());
    }
}

#[derive(Debug, Clone, Default)]
pub struct Controls {
    pub cancel: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
}
impl Controls {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed)
    }
    pub fn ready(&self) -> bool {
        while self.pause.load(Ordering::Relaxed) && !self.cancelled() {
            thread::sleep(Duration::from_millis(100))
        }
        !self.cancelled()
    }
}

/// The placement as it was when this batch was made. It remains searchable
/// offline and can be carried forward when the user reuses a cutout.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Placement {
    pub store: String,
    pub product_id: String,
    pub media_id: String,
    pub title: String,
    pub handle: String,
    pub position: usize,
    pub first_photo: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Input {
    pub path: PathBuf,
    pub label: String,
    /// Pinned at catalog inspection or inherited from a verified input or cutout.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub source_sha256: Option<String>,
    /// Original Shopify upload. Reusing a cutout changes the input bytes,
    /// but this pin must still refer to the photo seen at catalog inspection.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub shopify_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub listing: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub other_listings: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub placements: Vec<Placement>,
}
impl Input {
    pub fn local(path: PathBuf) -> Self {
        let label = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into();
        Self {
            path,
            label,
            source_sha256: None,
            shopify_sha256: None,
            listing: None,
            other_listings: Vec::new(),
            placements: Vec::new(),
        }
    }
    pub fn listing_count(&self) -> usize {
        usize::from(self.listing.is_some()) + self.other_listings.len()
    }
    pub fn matches(&self, term: &str) -> bool {
        term.is_empty()
            || self.label.to_lowercase().contains(term)
            || self
                .listing
                .iter()
                .chain(&self.other_listings)
                .any(|s| s.to_lowercase().contains(term))
            || self.placements.iter().any(|p| {
                p.title.to_lowercase().contains(term) || p.handle.to_lowercase().contains(term)
            })
    }
    pub fn shared_key(&self) -> &std::ffi::OsStr {
        self.source_sha256
            .as_deref()
            .map(std::ffi::OsStr::new)
            .unwrap_or_else(|| self.path.as_os_str())
    }
}

/// Collapse selected associations of a shared Shopify image, in first-selected order.
/// Local files keep their own names and are never grouped by visual similarity.
pub fn group_shared(inputs: Vec<Input>) -> Vec<Input> {
    let mut seen = BTreeMap::<std::ffi::OsString, usize>::new();
    let mut output = Vec::<Input>::new();
    for item in inputs {
        if let Some(key) = item.listing.as_ref() {
            if let Some(&n) = seen.get(item.shared_key()) {
                let target = &mut output[n];
                target.other_listings.push(key.clone());
                target.other_listings.extend(item.other_listings);
                target.placements.extend(item.placements);
                continue;
            }
            seen.insert(item.shared_key().to_os_string(), output.len());
        }
        output.push(item);
    }
    output
}

#[derive(Clone, Debug)]
pub struct Job {
    pub inputs: Vec<Input>,
    pub output: PathBuf,
    pub preset: Preset,
    pub options: Options,
    pub resume: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub inputs: Vec<Input>,
    pub model: Identity,
    pub preset: Preset,
    pub options: Options,
    pub hashes: Vec<Option<String>>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Item {
    pub index: usize,
    pub input: Input,
    /// The operation actually applied to this photo can differ from the batch's
    /// chosen model when existing cutouts are mixed with opaque originals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_source: Option<MaskSource>,
    pub geometry: Option<Geometry>,
    pub cutout: Option<PathBuf>,
    pub export: Option<PathBuf>,
    pub cutout_sha256: Option<String>,
    pub export_sha256: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskSource {
    Model,
    Adapter,
    Manual,
    Transparency,
    Frame,
}

impl MaskSource {
    pub fn inferred(self) -> bool {
        matches!(self, Self::Model | Self::Adapter)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Model => "Model cutout",
            Self::Adapter => "Adapter cutout",
            Self::Manual => "Hand-drawn mask",
            Self::Transparency => "Existing transparency",
            Self::Frame => "Background kept",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub total: usize,
    pub saved: usize,
    pub failed: usize,
    pub warned: usize,
    pub skipped: usize,
    pub stopped: bool,
}

pub enum Progress {
    /// The manifest is durable. The batch can now be reopened even after a crash.
    Started,
    Message(String),
    Item(Box<Item>),
}

pub fn filename(index: usize, label: &str) -> String {
    let stem = Path::new(label)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let name = stem
        .chars()
        .take(65)
        .map(|c| {
            if c.is_alphanumeric() || "-_".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect::<String>();
    format!("{:05}-{}", index + 1, name.trim_matches('-'))
}

fn item_paths(job: &Manifest, index: usize) -> (PathBuf, PathBuf) {
    let name = filename(index, &job.inputs[index].label);
    (
        PathBuf::from(format!("cutouts/{name}.png")),
        PathBuf::from(format!("normalized/{name}.{}", job.preset.format.suffix())),
    )
}

/// If power failed between saving an image and appending the report, regenerate
/// it and compare every byte by digest. Never replace a differing or linked file.
fn write_result(
    path: &Path,
    resume: bool,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<String> {
    if !path.try_exists()? {
        write_new(path, write)?;
        return hub::digest(path);
    }
    ensure!(
        resume && fs::symlink_metadata(path)?.is_file(),
        "Unexpected file: {}",
        path.display()
    );
    let mut new = NamedTempFile::new_in(path.parent().context("Missing image directory")?)?;
    write(new.as_file_mut())?;
    new.as_file_mut().flush()?;
    let expected = hub::digest(new.path())?;
    ensure!(
        expected == hub::digest(path)?,
        "Unconfirmed image differs from the regenerated result. Preserved {}. Choose a new batch folder.",
        path.display()
    );
    Ok(expected)
}

pub(crate) fn source(job: &Manifest, index: usize) -> Result<RgbaImage> {
    let input = job.inputs.get(index).context("Unknown batch input")?;
    let bytes = imaging::read_bytes(&input.path)?;
    let observed = hub::hex(&bytes);
    ensure!(
        input
            .source_sha256
            .as_ref()
            .is_none_or(|pin| pin == &observed),
        "Image changed since inspection. Restore the original before retrying, or recheck the catalog and start a new batch."
    );
    ensure!(
        job.hashes.get(index).and_then(Option::as_ref) == Some(&observed),
        "Input changed after this batch started"
    );
    Ok(imaging::decode(&bytes)?.into_rgba8())
}

fn process(
    engine: &mut Engine,
    folder: &Path,
    job: &Manifest,
    index: usize,
    resume: bool,
) -> Result<Item> {
    let image = source(job, index)?;
    let skipped = job.options.keep_alpha && image.pixels().any(|p| p[3] == 0);
    let mask_source = if skipped {
        MaskSource::Transparency
    } else if job.options.adapter.is_some() {
        MaskSource::Adapter
    } else if job.model.device.is_some() {
        MaskSource::Model
    } else if job.options.model.trim() == "frame" {
        MaskSource::Frame
    } else {
        MaskSource::Transparency
    };
    let subject = if skipped {
        image
    } else {
        engine.cutout(image)?
    };
    save_result(folder, job, index, &subject, mask_source, resume)
}

fn save_result(
    folder: &Path,
    job: &Manifest,
    index: usize,
    subject: &RgbaImage,
    mask_source: MaskSource,
    resume: bool,
) -> Result<Item> {
    let (cutout, export) = item_paths(job, index);
    let path = folder.join(&cutout);
    let dest = folder.join(&export);
    let (output, mut geometry) = imaging::normalize(subject, &job.preset)?;
    if mask_source != MaskSource::Frame {
        geometry.check_mask(
            subject,
            mask_source.inferred() || mask_source == MaskSource::Manual,
        );
    }
    let cutout_sha256 = write_result(&path, resume, |f| {
        imaging::encode(subject, Format::Png, 100, f)
    })?;
    let export_sha256 = write_result(&dest, resume, |f| {
        imaging::encode(&output, job.preset.format, job.preset.quality, f)
    })?;
    Ok(Item {
        index,
        input: job.inputs[index].clone(),
        mask_source: Some(mask_source),
        geometry: Some(geometry),
        cutout: Some(cutout),
        export: Some(export),
        cutout_sha256: Some(cutout_sha256),
        export_sha256: Some(export_sha256),
        error: None,
    })
}

/// Finish one failed photo without rerunning a model. Keep its failure in
/// the journal and append the first successful result under the batch lock.
pub(crate) fn manual(
    folder: &Path,
    job: &Manifest,
    index: usize,
    photo: &RgbaImage,
) -> Result<Item> {
    let _guard = lock(folder)?;
    let path = folder.join("luxor-job.json");
    ensure!(
        regular_file(&path)? && serde_json::from_reader::<_, Manifest>(File::open(path)?)? == *job,
        "Batch settings changed. Reopen the batch first."
    );
    for dir in ["cutouts", "normalized"] {
        ensure!(
            fs::symlink_metadata(folder.join(dir))?.is_dir(),
            "Output directories cannot be links"
        );
    }
    let previous = parse_report(folder, job, false)?;
    ensure!(
        previous
            .items
            .get(&index)
            .is_some_and(|row| row.error.is_some()),
        "This photo already has a result or is missing. Reopen the batch first."
    );
    crate::brush::Editor::verify(&source(job, index)?, photo)?;
    ensure!(
        photo.pixels().any(|p| p[3] == 0),
        "Leave the background transparent. Use Keep background to save a full frame."
    );
    ensure!(
        previous.trailing.is_none(),
        "Interrupted batch report. Resume the batch before drawing a new mask."
    );
    let mut report = previous.append_to(folder)?;
    let item = save_result(folder, job, index, photo, MaskSource::Manual, true)?;
    writeln!(report, "{}", serde_json::to_string(&item)?)?;
    report.sync_data()?;
    Ok(item)
}

pub fn read_report(folder: &Path, job: &Manifest, verify: bool) -> Result<BTreeMap<usize, Item>> {
    Ok(parse_report(folder, job, verify)?.items)
}

#[derive(Default)]
struct Report {
    items: BTreeMap<usize, Item>,
    trailing: Option<Vec<u8>>,
}
impl Report {
    /// Only called under the batch lock, after all completed rows were verified.
    fn append_to(&self, folder: &Path) -> Result<File> {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(folder.join("report.jsonl"))?;
        file.seek(SeekFrom::End(0))?;
        if let Some(tail) = &self.trailing {
            if tail.is_empty() {
                file.write_all(b"\n")?;
            } else {
                let mut backup = tempfile::Builder::new()
                    .prefix("incomplete-report-")
                    .suffix(".txt")
                    .tempfile_in(folder)?;
                backup.write_all(tail)?;
                backup.as_file().sync_all()?;
                backup.keep()?;
                let good = file
                    .metadata()?
                    .len()
                    .checked_sub(tail.len() as u64)
                    .context("Report changed during resume")?;
                file.set_len(good)?;
                file.seek(SeekFrom::Start(good))?;
            }
            file.sync_data()?;
        }
        Ok(file)
    }
}
fn parse_report(folder: &Path, job: &Manifest, verify: bool) -> Result<Report> {
    let mut parsed = Report::default();
    let report = folder.join("report.jsonl");
    if !regular_file(&report)? {
        return Ok(parsed);
    }
    let mut reader = BufReader::new(File::open(&report)?);
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let complete = line.ends_with(b"\n");
        let item: Item = match serde_json::from_slice(&line) {
            Ok(row) => row,
            Err(e) if !complete && e.is_eof() => {
                parsed.trailing = Some(line);
                break;
            }
            Err(e) => return Err(e).context("Damaged batch report; inspect it before resuming"),
        };
        if !complete {
            parsed.trailing = Some(Vec::new())
        }
        ensure!(
            job.inputs.get(item.index) == Some(&item.input),
            "Report does not match batch"
        );
        if item.error.is_none() {
            let (a, b) = item_paths(job, item.index);
            ensure!(
                item.cutout.as_ref() == Some(&a) && item.export.as_ref() == Some(&b),
                "Unexpected output names in report"
            );
            if verify {
                for (f, h) in [(a, &item.cutout_sha256), (b, &item.export_sha256)] {
                    let p = folder.join(f);
                    ensure!(
                        fs::symlink_metadata(&p)?.is_file()
                            && h.as_ref() == Some(&hub::digest(&p)?),
                        "Edited result detected: {}. Save corrections separately before resuming.",
                        p.display()
                    );
                }
            }
        }
        parsed.items.insert(item.index, item);
    }
    Ok(parsed)
}

impl Job {
    pub fn run(self, ctrl: &Controls, mut progress: impl FnMut(Progress)) -> Result<Summary> {
        self.preset.bounds()?;
        ensure!(!self.inputs.is_empty(), "Select at least one image");
        let folder = &self.output;
        let metadata = folder.join("luxor-job.json");
        crate::create_private_dir(folder, true)?;
        let lock_path = folder.join(".lock");
        if self.resume {
            ensure!(
                regular_file(&metadata)?,
                "Choose a previous job folder to resume"
            );
        }
        // A failed or cancelled model download leaves only the lock. Permit
        // retrying there, without ever reusing an unrelated output folder.
        let empty = || -> Result<()> {
            for entry in folder.read_dir()? {
                ensure!(
                    entry?.path() == lock_path,
                    "Output is not empty; use a new folder or resume the previous job"
                );
            }
            Ok(())
        };
        if !self.resume {
            empty()?;
        }
        let _guard = lock(folder)?;
        if !self.resume {
            empty()?;
        }
        progress(Progress::Message("Checking original files…".into()));
        let mut hashes = Vec::new();
        for input in &self.inputs {
            if !ctrl.ready() {
                return Ok(Summary {
                    stopped: true,
                    ..Default::default()
                });
            }
            // Keep an existing source pin even when the file was temporarily
            // replaced or missing. Processing verifies the bytes before use.
            // On resume, re-read every input, including previously saved rows.
            let sha = if !self.resume
                && let Some(pin) = &input.source_sha256
            {
                hub::check_sha(pin)?;
                Some(pin.clone())
            } else if input.path.is_file()
                && input
                    .path
                    .metadata()
                    .is_ok_and(|m| m.len() <= imaging::MAX_INPUT_BYTES)
            {
                hub::digest(&input.path).ok()
            } else {
                None
            };
            hashes.push(sha);
        }
        let result =
            Engine::load_controlled(&self.options, ctrl, &mut |s| progress(Progress::Message(s)));
        if !ctrl.ready() {
            return Ok(Summary {
                stopped: true,
                total: self.inputs.len(),
                ..Default::default()
            });
        }
        let mut engine = result?;
        let job = Manifest {
            version: VERSION.into(),
            inputs: self.inputs,
            model: engine.identity.clone(),
            preset: self.preset,
            options: self.options,
            hashes,
        };
        if self.resume {
            let old: Manifest = serde_json::from_slice(&fs::read(&metadata)?)?;
            ensure!(
                old == job,
                "Settings, model or source bytes changed. Start a new batch instead."
            );
        } else {
            write_new(&metadata, |w| Ok(serde_json::to_writer_pretty(w, &job)?))?;
        }
        for dir in ["cutouts", "normalized"] {
            let sub = folder.join(dir);
            if !sub.try_exists()? {
                fs::create_dir(&sub)?;
            }
            ensure!(
                fs::symlink_metadata(&sub)?.is_dir(),
                "Output directories cannot be links"
            );
        }
        let previous = parse_report(folder, &job, true)?;
        let mut report = previous.append_to(folder)?;
        let mut old = previous.items;
        progress(Progress::Started);
        let mut summary = Summary {
            total: job.inputs.len(),
            ..Default::default()
        };
        for (index, input) in job.inputs.iter().enumerate() {
            if !ctrl.ready() {
                summary.stopped = true;
                break;
            }
            progress(Progress::Message(format!(
                "{} / {} · {}",
                index + 1,
                summary.total,
                input.label
            )));
            let item =
                if let Some(item) = old.remove(&index).filter(|r| r.error.is_none()) {
                    summary.skipped += 1;
                    item
                } else {
                    let item = process(&mut engine, folder, &job, index, self.resume)
                        .unwrap_or_else(|e| Item {
                            index,
                            input: input.clone(),
                            mask_source: None,
                            geometry: None,
                            cutout: None,
                            export: None,
                            cutout_sha256: None,
                            export_sha256: None,
                            error: Some(format!("{e:#}")),
                        });
                    writeln!(report, "{}", serde_json::to_string(&item)?)?;
                    report.sync_data()?;
                    item
                };
            if item.error.is_some() {
                summary.failed += 1;
            } else {
                summary.saved += 1;
            }
            if item
                .geometry
                .as_ref()
                .is_some_and(|g| !g.warnings.is_empty())
            {
                summary.warned += 1;
            }
            progress(Progress::Item(Box::new(item)));
        }
        Ok(summary)
    }
    pub fn resume_local(folder: &Path) -> Result<Self> {
        let f = folder.join("luxor-job.json");
        let spec: Manifest = serde_json::from_reader(File::open(&f)?)?;
        if spec.options.adapter.is_some() {
            bail!("Select an executable explicitly to resume an adapter job");
        }
        Ok(Self {
            inputs: spec.inputs,
            output: folder.into(),
            preset: spec.preset,
            options: spec.options,
            resume: true,
        })
    }
}
