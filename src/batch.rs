//! Deterministic batches. Each output is committed without replacing an existing file.
use crate::{
    VERSION, hub,
    imaging::{self, Geometry},
    model::{Engine, Identity, Options},
    preset::{Format, Preset},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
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
    fs::create_dir_all(parent)?;
    fs::create_dir(&folder)?;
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Input {
    pub path: PathBuf,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub listing: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub other_listings: Vec<String>,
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
            listing: None,
            other_listings: Vec::new(),
        }
    }
}

/// Collapse selected associations of a shared Shopify image, in first-selected order.
/// Local files keep their own names and are never grouped by visual similarity.
pub fn group_shared(inputs: Vec<Input>) -> Vec<Input> {
    let mut seen = BTreeMap::<PathBuf, usize>::new();
    let mut output = Vec::<Input>::new();
    for item in inputs {
        if let Some(key) = item.listing.as_ref() {
            if let Some(&n) = seen.get(&item.path) {
                let target = &mut output[n];
                target.other_listings.push(key.clone());
                target.other_listings.extend(item.other_listings);
                continue;
            }
            seen.insert(item.path.clone(), output.len());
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
    pub geometry: Option<Geometry>,
    pub cutout: Option<PathBuf>,
    pub export: Option<PathBuf>,
    pub cutout_sha256: Option<String>,
    pub export_sha256: Option<String>,
    pub error: Option<String>,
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

fn process(engine: &mut Engine, folder: &Path, job: &Manifest, index: usize) -> Result<Item> {
    let input = &job.inputs[index];
    let (cutout, export) = item_paths(job, index);
    let path = folder.join(&cutout);
    let dest = folder.join(&export);
    ensure!(
        !path.try_exists()? && !dest.try_exists()?,
        "An output exists without a completed report entry. Inspect it or choose a new run folder."
    );
    ensure!(
        input.path.metadata()?.len() <= imaging::MAX_INPUT_BYTES,
        "Input exceeds 256 MiB"
    );
    let bytes = fs::read(&input.path)?;
    ensure!(
        job.hashes[index].as_deref() == Some(&hub::hex(&bytes)),
        "Input changed after this batch started"
    );
    let image = imaging::decode(&bytes)?.into_rgba8();
    let subject = if job.options.keep_alpha && image.pixels().any(|p| p[3] == 0) {
        image
    } else {
        engine.cutout(image)?
    };
    let (output, mut geometry) = imaging::normalize(&subject, &job.preset)?;
    if job.model.device.is_some()
        && let Some([l, t, r, b]) = imaging::bounds(&subject)
        && (l == 0 || t == 0 || r == subject.width() || b == subject.height())
    {
        geometry.warnings.push(
            "Mask touches the edge of the source. Check for clipping or leftover background."
                .into(),
        );
    }
    write_new(&path, |f| imaging::encode(&subject, Format::Png, 100, f))?;
    write_new(&dest, |f| {
        imaging::encode(&output, job.preset.format, job.preset.quality, f)
    })?;
    Ok(Item {
        index,
        input: input.clone(),
        geometry: Some(geometry),
        cutout: Some(cutout),
        export: Some(export),
        cutout_sha256: Some(hub::digest(&path)?),
        export_sha256: Some(hub::digest(&dest)?),
        error: None,
    })
}

pub fn read_report(folder: &Path, job: &Manifest, verify: bool) -> Result<BTreeMap<usize, Item>> {
    let mut items = BTreeMap::new();
    let report = folder.join("report.jsonl");
    if !report.try_exists()? {
        return Ok(items);
    }
    ensure!(
        fs::symlink_metadata(&report)?.is_file(),
        "Refusing a symlinked report"
    );
    for line in BufReader::new(File::open(&report)?).lines() {
        let item: Item = serde_json::from_str(&line?)
            .context("Damaged batch report; inspect the last line before resuming")?;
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
        items.insert(item.index, item);
    }
    Ok(items)
}

impl Job {
    pub fn run(self, ctrl: &Controls, mut progress: impl FnMut(Progress)) -> Result<Summary> {
        self.preset.bounds()?;
        ensure!(!self.inputs.is_empty(), "Select at least one image");
        let folder = &self.output;
        let metadata = folder.join("luxor-job.json");
        fs::create_dir_all(folder)?;
        if self.resume {
            ensure!(metadata.is_file(), "Choose a previous job folder to resume");
        } else {
            ensure!(
                folder.read_dir()?.next().is_none(),
                "Output is not empty; use a new folder or resume the previous job"
            );
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(folder.join(".lock"))?;
        lock.try_lock()
            .context("Another process is using this output directory")?;
        progress(Progress::Message("Checking original files…".into()));
        let mut hashes = Vec::new();
        for input in &self.inputs {
            if !ctrl.ready() {
                return Ok(Summary {
                    stopped: true,
                    ..Default::default()
                });
            }
            let sha = if input.path.is_file()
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
        let mut engine = Engine::load(&self.options, &mut |s| progress(Progress::Message(s)))?;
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
        let mut old = read_report(folder, &job, true)?;
        let mut report = OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join("report.jsonl"))?;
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
            let item = if let Some(item) = old.remove(&index).filter(|r| r.error.is_none()) {
                summary.skipped += 1;
                item
            } else {
                let item = process(&mut engine, folder, &job, index).unwrap_or_else(|e| Item {
                    index,
                    input: input.clone(),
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
