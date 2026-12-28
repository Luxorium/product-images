//! Each operation owns its inputs. Workers can only update the UI via events.
use super::{
    App, Dialog, Filter, Page,
    background::{Source, Subject},
    changes::{Change, Changes},
    detail::Retouch,
    thumbs::Thumbs,
    widgets::quantity,
};
use crate::{
    app_data,
    audit::{Audit, Inspection, Status},
    batch::{self, Controls, Input, Job, Manifest, Progress, Summary},
    brush::Editor,
    imaging,
    model::{Device, Options},
    preset::Preset,
    review::{self, Entry, Mark},
    shopify::{Coverage, Listing, Store, TemporaryFailure, inspect_catalog},
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct BatchInfo {
    pub label: String,
    pub description: String,
}

/// The millisecond suffix is part of a generated folder name. Display UTC to
/// make recent batches recognizable; leave arbitrary user folder names alone.
pub(super) fn history_title(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if let Some(stamp) = name.strip_prefix("Luxor-")
        && stamp.len() == 13
        && let Ok(ms) = stamp.parse::<u64>()
    {
        let date = httpdate::fmt_http_date(std::time::UNIX_EPOCH + Duration::from_millis(ms));
        return format!("{} UTC", &date[5..25]);
    }
    name.into_owned()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Prefs {
    pub preset: Preset,
    pub recent_colors: Vec<[u8; 3]>,
    pub folder: PathBuf,
    pub recent: Vec<PathBuf>,
    pub batches: HashMap<PathBuf, BatchInfo>,
    pub source: Option<String>,
    device: Device,
    threads: usize,
    keep_alpha: bool,
    pub auto_sync: bool,
    pub interval_minutes: u64,
    pub group_shared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_store: Option<String>,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            preset: Preset::default(),
            recent_colors: Vec::new(),
            folder: PathBuf::new(),
            recent: Vec::new(),
            batches: HashMap::new(),
            source: None,
            device: Device::Cpu,
            threads: Options::default().threads,
            keep_alpha: true,
            auto_sync: true,
            interval_minutes: 15,
            group_shared: true,
            public_store: None,
        }
    }
}
impl Prefs {
    fn remember_color(&mut self, preset: &Preset) {
        if let Some(color) = preset.background
            && color != [0; 3]
            && color != [255; 3]
        {
            self.recent_colors.retain(|&c| c != color);
            self.recent_colors.insert(0, color);
            self.recent_colors.truncate(5);
        }
    }
    pub fn startup_store(&self) -> Option<Store> {
        Store::published(self.public_store.as_deref()?).ok()
    }
    pub fn remember_store(&mut self, store: &Store, enabled: bool) {
        self.public_store = if enabled && !store.admin() {
            Some(store.domain().into())
        } else {
            None
        };
    }
    pub fn options(&self, override_model: Option<String>) -> Options {
        let explicit = override_model.is_some();
        let model = override_model
            .or_else(|| self.source.clone())
            .unwrap_or_else(|| "birefnet-512".into());
        let inference = !matches!(model.as_str(), "alpha" | "frame");
        Options {
            model,
            keep_alpha: inference && self.keep_alpha,
            device: if inference && !explicit {
                self.device
            } else {
                Device::Cpu
            },
            threads: self.threads.clamp(1, 64),
            ..Default::default()
        }
    }
    fn remember_model(&mut self, options: &Options) {
        // Executables and URLs with query strings must be selected explicitly each session.
        if options.adapter.is_some() || options.model.contains('?') {
            return;
        }
        self.source = Some(options.model.clone());
        if !matches!(options.model.as_str(), "alpha" | "frame") {
            self.device = options.device;
            self.threads = options.threads;
            self.keep_alpha = options.keep_alpha;
        }
    }
    pub fn load() -> Self {
        let mut prefs = app_data()
            .ok()
            .and_then(|d| fs::read(d.join("desktop.json")).ok())
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .unwrap_or_default();
        if prefs.preset.bounds().is_err() {
            prefs.preset = Preset::default()
        }
        prefs.interval_minutes = prefs.interval_minutes.clamp(5, 1440);
        if prefs.folder.as_os_str().is_empty() {
            prefs.folder = directories::UserDirs::new()
                .map(|d| {
                    d.picture_dir()
                        .unwrap_or(d.home_dir())
                        .join("Luxor Product Images")
                })
                .unwrap_or_else(|| PathBuf::from("Luxor Product Images"));
        }
        prefs
    }
    pub fn save(&self) -> Result<()> {
        let dir = app_data()?;
        crate::create_private_dir(&dir, true)?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.as_file().sync_all()?;
        temp.persist(dir.join("desktop.json"))?;
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Photo {
    pub input: Option<Input>,
    pub listing: Option<Listing>,
    pub inspection: Option<Inspection>,
    pub audit: Audit,
    pub selected: bool,
    pub change: Option<Change>,
}
impl Photo {
    fn read(input: Result<Input>, listing: Option<Listing>, preset: &Preset) -> Self {
        let error = input.as_ref().err().map(|e| format!("{e:#}"));
        let mut input = input.ok();
        let measure = input.as_mut().map(|i| {
            Inspection::read_pinned(&i.path, preset.background).map(|(info, hash)| {
                i.source_sha256 = Some(hash);
                info
            })
        });
        let (inspection, audit) = match measure {
            Some(Ok(info)) => {
                let audit = info.compare(preset).unwrap_or_else(|e| Audit {
                    status: Status::Review,
                    reasons: vec![e.to_string()],
                });
                (Some(info), audit)
            }
            value => {
                let message = value
                    .and_then(Result::err)
                    .map(|e| format!("{e:#}"))
                    .or(error)
                    .unwrap_or_else(|| "Image not available".into());
                (
                    None,
                    Audit {
                        status: Status::Review,
                        reasons: vec![message],
                    },
                )
            }
        };
        Self {
            input,
            listing,
            inspection,
            audit,
            selected: false,
            change: None,
        }
    }
    pub fn title(&self) -> String {
        if let Some(l) = &self.listing {
            return format!("{}  ·  {}", l.title, l.position);
        }
        self.input
            .as_ref()
            .map(|s| s.label.clone())
            .unwrap_or_else(|| "Missing photo".into())
    }
    pub fn eligible(&self) -> bool {
        self.input.is_some() && self.inspection.is_some()
    }
    pub fn matches(&self, search: &str) -> bool {
        search.is_empty()
            || self.title().to_lowercase().contains(search)
            || self.listing.as_ref().is_some_and(|s| {
                s.handle.to_lowercase().contains(search)
                    || s.product_id.to_lowercase().contains(search)
                    || s.media_id.to_lowercase().contains(search)
            })
    }
    pub fn visible(&self, filter: Filter, scope: super::GalleryScope, term: &str) -> bool {
        let status = match filter {
            Filter::Needs => self.audit.status == Status::NeedsWork,
            Filter::Meets => self.audit.status == Status::Meets,
            Filter::Manual => self.audit.status == Status::Review,
            _ => true,
        };
        status && scope.includes(self) && self.matches(term)
    }
    pub fn reassess(&mut self, p: &Preset) {
        if let Some(info) = &self.inspection
            && let Ok(audit) = info.compare(p)
        {
            self.audit = audit
        }
    }
}

/// Re-adding an existing path is a fresh inspection. Carry a selection over
/// only when it still refers to the same image bytes.
fn merge_local(photos: &mut Vec<Photo>, rows: Vec<Photo>) -> usize {
    let mut positions: HashMap<_, _> = photos
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((p.input.as_ref()?.path.clone(), i)))
        .collect();
    let mut cleared = 0;
    for mut next in rows {
        let Some(input) = next.input.as_ref() else {
            continue;
        };
        if let Some(&i) = positions.get(&input.path) {
            let old = &photos[i];
            next.selected = old.selected
                && next.eligible()
                && old.input.as_ref().is_some_and(|prior| {
                    prior.source_sha256.is_some() && prior.source_sha256 == input.source_sha256
                });
            cleared += usize::from(old.selected && !next.selected);
            photos[i] = next;
        } else {
            positions.insert(input.path.clone(), photos.len());
            photos.push(next);
        }
    }
    cleared
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Scan,
    Model,
    Preview,
    Shop,
    RenewAdmin,
    Batch,
    Open,
    Export,
    Editor,
    Correction,
    Audit,
    Group,
}
impl Kind {
    pub fn is_shop(self) -> bool {
        matches!(self, Self::Shop | Self::RenewAdmin)
    }
    pub fn can_stop(self) -> bool {
        self.is_shop()
            || matches!(
                self,
                Self::Scan | Self::Batch | Self::Group | Self::Model | Self::Export | Self::Preview
            )
    }
}
pub(super) struct Task {
    pub kind: Kind,
    pub ctrl: Controls,
    rx: Receiver<Event>,
}
enum Event {
    Text(String),
    Progress(usize, usize),
    Started(PathBuf),
    StoreStarted(Store),
    Photo(Box<Photo>),
    Row(Box<Entry>),
    Done(Box<Result<Outcome>>),
}
enum Outcome {
    Local(Vec<Photo>, bool),
    Preview(Subject),
    Prepared(String),
    Synced(Store, Vec<Photo>, Coverage, Result<Changes, String>),
    Completed(PathBuf, Summary),
    Opened(PathBuf, Box<Manifest>, Vec<Entry>),
    Exported(PathBuf),
    Editor(Box<Editor>),
    Edited(Box<Entry>),
    Reviewed(Vec<Entry>, Mark, usize),
    Report(PathBuf),
}
struct Worker {
    ctx: egui::Context,
    tx: Sender<Event>,
    ctrl: Controls,
}
impl Worker {
    fn send(&self, event: Event) {
        if self.tx.send(event).is_err() {
            self.ctrl.cancel();
        }
        self.ctx.request_repaint();
    }
    fn message(&self, text: impl Into<String>) {
        self.send(Event::Text(text.into()));
    }
    fn step(&self, i: usize, total: usize) {
        self.send(Event::Progress(i, total));
    }
    fn ready(&self) -> Result<()> {
        ensure!(self.ctrl.ready(), "Stopped");
        Ok(())
    }
}

fn sample_files() -> Result<Vec<PathBuf>> {
    let dir = app_data()?.join("samples").join(crate::VERSION);
    crate::create_private_dir(&dir, true)?;
    let assets: [(&str, &[u8]); 6] = [
        (
            "Amber fragrance",
            include_bytes!("../../assets/perfume.png"),
        ),
        ("Cedar hand wash", include_bytes!("../../assets/lotion.png")),
        ("Dusk gift box", include_bytes!("../../assets/box.png")),
        ("Facial oil", include_bytes!("../../assets/serum.png")),
        ("Rose balm", include_bytes!("../../assets/cream.png")),
        ("Skincare trio", include_bytes!("../../assets/set.png")),
    ];
    let mut files = Vec::new();
    for (label, data) in assets {
        let path = dir.join(format!("{label}.png"));
        if !path.try_exists()? {
            batch::write_new(&path, |w| Ok(w.write_all(data)?))?;
        }
        files.push(path);
    }
    Ok(files)
}

impl App {
    fn start(
        &mut self,
        kind: Kind,
        message: &str,
        worker: impl FnOnce(&Worker) -> Result<Outcome> + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctrl = Controls::default();
        let w = Worker {
            ctx: self.ctx.clone(),
            ctrl: ctrl.clone(),
            tx,
        };
        self.task = Some(Task { rx, kind, ctrl });
        self.message = message.into();
        self.progress = None;
        self.error = None;
        if kind != Kind::Preview {
            self.dialog = None;
        }
        thread::spawn(move || {
            let result = worker(&w);
            w.send(Event::Done(Box::new(result)));
        });
        self.ctx.request_repaint();
    }
    pub(super) fn scan(&mut self, paths: Vec<PathBuf>, append: bool, demo: bool) {
        if self.store.is_some() || (demo && !self.photos.is_empty()) {
            self.modal(Dialog::ReplaceCatalog(paths.into(), demo));
            return;
        }
        self.scan_local(paths, append, demo);
    }
    pub(super) fn scan_local(&mut self, paths: Vec<PathBuf>, append: bool, demo: bool) {
        self.start_scan(append, move || {
            if demo {
                sample_files()
            } else {
                batch::discover(&paths)
            }
        });
    }
    pub(super) fn rescan(&mut self) {
        if self.store.is_some() || self.photos.is_empty() {
            return;
        }
        let paths = self
            .photos
            .iter()
            .filter_map(|p| Some(p.input.as_ref()?.path.clone()))
            .collect();
        self.start_scan(true, move || Ok(paths));
    }
    fn start_scan(
        &mut self,
        append: bool,
        discover: impl FnOnce() -> Result<Vec<PathBuf>> + Send + 'static,
    ) {
        let p = self.prefs.preset.clone();
        self.start(Kind::Scan, "Checking product photos…", move |w| {
            let paths = discover()?;
            let total = paths.len();
            let mut rows = Vec::with_capacity(total);
            for (i, path) in paths.into_iter().enumerate() {
                w.ready()?;
                let input = Input::local(path);
                w.message(format!("Checking {}  ·  {} / {total}", input.label, i + 1));
                rows.push(Photo::read(Ok(input), None, &p));
                w.step(i + 1, total);
            }
            w.ready()?;
            Ok(Outcome::Local(rows, append))
        });
    }
    pub(super) fn sync(&mut self, store: Store) {
        self.sync_catalog(store, Kind::Shop);
    }
    pub(super) fn renew_admin(&mut self, store: &Store, token: String) -> Result<()> {
        self.sync_catalog(store.renewed(token)?, Kind::RenewAdmin);
        Ok(())
    }
    fn sync_catalog(&mut self, store: Store, kind: Kind) {
        // Stream previews only onto a blank catalog. Keep a local selection
        // intact if a connection is cancelled after reading product metadata.
        // A candidate token must complete the entire refresh before adoption,
        // even if the old session was stopped before the first photo arrived.
        let initial = kind == Kind::Shop && self.last_sync.is_none() && self.photos.is_empty();
        let selected: HashMap<_, _> = if self
            .store
            .as_ref()
            .is_some_and(|s| s.domain() == store.domain())
        {
            self.photos
                .iter()
                .filter(|row| row.selected)
                .filter_map(|row| {
                    Some((
                        row.listing.as_ref()?.key(),
                        row.input.as_ref()?.shared_key().to_os_string(),
                    ))
                })
                .collect()
        } else {
            HashMap::new()
        };
        let preset = self.prefs.preset.clone();
        self.start(kind, "Connecting to Shopify…", move |w| {
            let catalog = store.catalog_with_coverage(&w.ctrl, |n| {
                w.message(format!(
                    "Reading product listings  ·  {}",
                    quantity(n, "photo")
                ))
            })?;
            let listings = catalog.photos;
            let count = listings.len();
            let mut rows = Vec::with_capacity(count);
            if initial {
                w.send(Event::StoreStarted(store.clone()));
            }
            if count > 0 {
                w.message(format!("Checking {}…", quantity(count, "listing photo")));
            }
            inspect_catalog(
                &store,
                &listings,
                preset.background,
                &w.ctrl,
                |i, item, checked| {
                    w.ready()?;
                    let photo = match checked {
                        Ok((input, inspection)) => Photo {
                            change: None,
                            selected: selected
                                .get(&item.key())
                                .is_some_and(|v| v == input.shared_key()),
                            input: Some(input),
                            listing: Some(item.clone()),
                            audit: inspection.compare(&preset)?,
                            inspection: Some(inspection),
                        },
                        Err(e) => Photo::read(Err(e), Some(item.clone()), &preset),
                    };
                    w.ready()?;
                    if initial {
                        w.send(Event::Photo(Box::new(photo.clone())));
                    }
                    rows.push(photo);
                    if (i + 1) % 10 == 0 || i + 1 == count {
                        w.message(format!("Checking {}  ·  {} / {count}", item.title, i + 1));
                        w.step(i + 1, count);
                    }
                    Ok(())
                },
            )?;
            w.ready()?;
            let changes = Changes::sync(&store, &mut rows).map_err(|e| format!("{e:#}"));
            Ok(Outcome::Synced(store, rows, catalog.coverage, changes))
        });
    }
    pub(super) fn options_for_selection(&self) -> Options {
        let all_alpha = self.photos.iter().filter(|p| p.selected).all(|p| {
            p.inspection.as_ref().is_some_and(|m| {
                m.transparency && m.bounds != Some([0, 0, m.dimensions[0], m.dimensions[1]])
            })
        });
        if self.options.keep_alpha && all_alpha {
            return Options::default();
        }
        self.options.clone()
    }
    pub(super) fn preview_photo(&mut self, photo: Source) {
        self.dialog_error = None;
        self.start(Kind::Preview, "Preparing preview…", move |w| {
            let subject = photo.infer(&w.ctrl, &mut |s| w.message(s))?;
            w.ready()?;
            Ok(Outcome::Preview(subject))
        });
    }
    pub(super) fn run(&mut self, resume: bool) {
        if self.busy() {
            return;
        }
        let options = self.options_for_selection();
        let inputs: Vec<_> = self
            .photos
            .iter()
            .filter(|p| p.selected && p.eligible())
            .filter_map(|p| p.input.clone())
            .collect();
        let inputs = if self.prefs.group_shared {
            batch::group_shared(inputs)
        } else {
            inputs
        };
        let preset = self.preset_draft.clone();
        let parent = self.prefs.folder.clone();
        let old = self.folder.clone();
        self.start_batch(move || {
            if resume {
                Job::resume_local(&old.context("Select a batch first")?)
            } else {
                let output = batch::unique_dir(&parent)?;
                Ok(Job {
                    inputs,
                    preset,
                    options,
                    output,
                    resume: false,
                })
            }
        });
    }
    pub(super) fn reuse(&mut self) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let ids = match self.dialog {
            Some(Dialog::Recolor(i)) => vec![i],
            _ => self.review_indices(),
        };
        let inputs: Result<Vec<_>> = ids
            .into_iter()
            .map(|i| &self.rows[i])
            .filter(|row| row.item.error.is_none())
            .map(|row| row.reuse(&folder))
            .collect();
        let mut options = Options::default();
        if self
            .manifest
            .as_ref()
            .is_some_and(|m| m.options.model == "frame")
        {
            options.model = "frame".into();
        }
        let parent = self.prefs.folder.clone();
        let preset = self.preset_draft.clone();
        self.start_batch(move || {
            Ok(Job {
                inputs: inputs?,
                preset,
                options,
                output: batch::unique_dir(&parent)?,
                resume: false,
            })
        });
    }
    pub(super) fn reprocess(&mut self) {
        let Some(manifest) = &self.manifest else {
            return;
        };
        let inputs: Result<Vec<_>> = self
            .review_indices()
            .into_iter()
            .map(|i| self.rows[i].original(manifest))
            .collect();
        let parent = self.prefs.folder.clone();
        let preset = self.preset_draft.clone();
        let options = self.options.clone();
        self.start_batch(move || {
            Ok(Job {
                inputs: inputs?,
                preset,
                options,
                output: batch::unique_dir(&parent)?,
                resume: false,
            })
        });
    }
    pub(super) fn mark_selected(&mut self, mark: Mark) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let selected: Vec<_> = self
            .review_selection
            .rows
            .iter()
            .map(|&i| self.rows[i].clone())
            .collect();
        self.start(Kind::Group, "Checking selected results…", move |w| {
            let rows = review::decide_group(&folder, &selected, mark, |i, total| {
                if i % 5 == 0 || i == total {
                    w.step(i, total);
                }
                w.ctrl.ready()
            })?;
            Ok(Outcome::Reviewed(rows, mark, selected.len()))
        });
    }
    fn start_batch(&mut self, prepare: impl FnOnce() -> Result<Job> + Send + 'static) {
        self.start(Kind::Batch, "Preparing your batch…", move |w| {
            let job = prepare()?;
            let folder = job.output.clone();
            let n = job.inputs.len();
            let mut prior: HashMap<_, _> = if job.resume {
                review::open(&folder)?
                    .1
                    .into_iter()
                    .map(|row| (row.item.index, row))
                    .collect()
            } else {
                HashMap::new()
            };
            let summary = job.run(&w.ctrl, |progress| match progress {
                Progress::Started => w.send(Event::Started(folder.clone())),
                Progress::Message(m) => w.message(m),
                Progress::Item(item) => {
                    w.step(item.index + 1, n);
                    let mut row = Entry::from(*item);
                    if let Some(saved) = prior.remove(&row.item.index)
                        && row.item.error.is_none()
                        && saved.item.export_sha256 == row.item.export_sha256
                    {
                        row = saved;
                    }
                    w.send(Event::Row(Box::new(row)));
                }
            })?;
            Ok(Outcome::Completed(folder, summary))
        });
    }
    pub(super) fn open_job(&mut self, dir: PathBuf) {
        self.start(Kind::Open, "Opening saved batch…", move |_| {
            let (manifest, rows) = review::open(&dir)?;
            Ok(Outcome::Opened(dir, Box::new(manifest), rows))
        });
    }
    pub(super) fn export_approved(&mut self, parent: PathBuf) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let rows = self.rows.clone();
        self.start(
            Kind::Export,
            "Verifying and copying approved results…",
            move |w| {
                Ok(Outcome::Exported(review::export_with_progress(
                    &folder,
                    &rows,
                    &parent,
                    |i, total| {
                        w.step(i, total);
                        w.ctrl.ready()
                    },
                )?))
            },
        );
    }
    pub(super) fn report(&mut self, path: PathBuf) {
        let rows = self.photos.clone();
        let preset = self.prefs.preset.clone();
        let shopify = self.store.as_ref().map(|store| serde_json::json!({
            "domain":store.domain(), "admin":store.admin(), "coverage": self.coverage,
            "sync_completed": self.last_sync.is_some(), "refresh_failed": self.sync_problem.is_some(),
        }));
        self.start(Kind::Audit, "Writing catalog report…", move |_| {
            batch::write_new(&path, |file| {
                let images=rows.into_iter().map(|r|{
                    let listing=r.listing.as_ref().map(|l|serde_json::json!({
                        "product_id":l.product_id,"media_id":l.media_id,"handle":l.handle,
                        "position":l.position,"first_photo":l.first_photo,"uses":l.uses,"revision":l.revision
                    }));
                    serde_json::json!({"title":r.title(),"listing":listing,"input":r.input,"inspection":r.inspection,"audit":r.audit,"change":r.change})
                }).collect::<Vec<_>>();
                serde_json::to_writer_pretty(
                    file,
                    &serde_json::json!({"preset":preset,"shopify":shopify,"images":images}),
                )?;
                Ok(())
            })?;
            Ok(Outcome::Report(path))
        })
    }
    pub(super) fn edit_mask(&mut self, n: usize) {
        let Some((folder, manifest)) = self.folder.clone().zip(self.manifest.clone()) else {
            return;
        };
        let row = self.rows[n].clone();
        self.start(Kind::Editor, "Reading original pixels…", move |_| {
            Ok(Outcome::Editor(Box::new(row.editor(&folder, &manifest)?)))
        });
    }
    pub(super) fn save_mask(&mut self, n: usize) {
        let Some((folder, manifest)) = self.folder.clone().zip(self.manifest.clone()) else {
            return;
        };
        let Some(edit) = &self.retouch else { return };
        let pixels = edit.editor.cutout();
        let mut row = self.rows[n].clone();
        self.start(
            Kind::Correction,
            "Normalizing the corrected mask…",
            move |_| {
                row.correct(&folder, &manifest, &pixels)?;
                Ok(Outcome::Edited(Box::new(row)))
            },
        );
    }
    fn remember(&mut self, folder: &Path) {
        self.prefs.recent.retain(|p| p != folder);
        self.prefs.recent.insert(0, folder.to_path_buf());
        self.prefs.recent.truncate(20);
        self.prefs
            .batches
            .retain(|path, _| self.prefs.recent.contains(path));
        self.save_prefs();
    }
    pub(super) fn save_prefs(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.error = Some(format!("Saving preferences: {e:#}"));
        }
    }
    fn loaded(&mut self, folder: PathBuf, manifest: Manifest, rows: Vec<Entry>) {
        self.review_selection = Default::default();
        let n = manifest.inputs.len();
        let unit = if n == 1 { "photo" } else { "photos" };
        self.prefs
            .batches
            .entry(folder.clone())
            .or_default()
            .description = format!(
            "{n} {unit}  ·  {}  ·  {}  ·  {}",
            manifest.model.name,
            super::gallery::layout_text(&manifest.preset),
            super::background::label(&manifest.preset)
        );
        self.remember(&folder);
        self.folder = Some(folder);
        self.rows = rows;
        self.manifest = Some(manifest);
        self.page = Page::Review;
        self.filter = Filter::All;
        self.search.clear();
        self.detail = None;
        self.thumbs = Thumbs::new(&self.ctx);
    }
    pub(super) fn clear_store(&mut self) {
        self.store = None;
        self.changes = None;
        self.coverage = None;
        self.last_sync = None;
        self.next_sync = None;
        self.sync_problem = None;
    }
    fn finish(&mut self, out: Outcome) -> Result<()> {
        match out {
            Outcome::Preview(subject) => {
                if matches!(self.dialog, Some(Dialog::Run | Dialog::Reprocess)) {
                    self.background.finish(&self.ctx, subject);
                    self.message = "Preview ready. No files saved.".into();
                } else {
                    self.message = "Preview closed".into();
                }
            }
            Outcome::Prepared(name) => {
                self.choose_model();
                self.message =
                    format!("{name} loaded successfully. Try a few photos to check the results.");
            }
            Outcome::Local(rows, append) => {
                ensure!(
                    self.store.is_none() || rows.iter().any(Photo::eligible),
                    "No readable local images. Your Shopify catalog is still connected."
                );
                if !append || self.store.is_some() {
                    self.photos.clear();
                }
                self.clear_store();
                let cleared = merge_local(&mut self.photos, rows);
                self.catalog_opened();
                self.message = format!(
                    "Checked {} against your image standards",
                    quantity(self.photos.len(), "photo")
                );
                if cleared > 0 {
                    self.message.push_str(&format!(
                        "  ·  Deselected changed or missing files: {cleared}"
                    ));
                }
            }
            Outcome::Synced(store, rows, coverage, changes) => {
                let same = self
                    .store
                    .as_ref()
                    .is_some_and(|s| s.domain() == store.domain());
                let errors = rows.iter().filter(|row| !row.eligible()).count();
                let lost = if same {
                    self.selected()
                        .saturating_sub(rows.iter().filter(|r| r.selected).count())
                } else {
                    0
                };
                self.message = format!(
                    "{}  ·  {} synced  ·  {errors} unavailable",
                    quantity(coverage.products, "product"),
                    quantity(rows.len() - errors, "photo")
                );
                if lost > 0 {
                    self.message
                        .push_str(&format!("  ·  Changed or unavailable selections: {lost}"));
                }
                if !coverage.without_images.is_empty() {
                    self.message.push_str(&format!(
                        "  ·  {} without photos",
                        quantity(coverage.without_images.len(), "product")
                    ));
                }
                self.changes = match changes {
                    Ok(summary) => {
                        if summary.count() + summary.removed > 0 {
                            self.message.push_str(&format!(
                                "  ·  {} new or changed  ·  {} removed",
                                summary.count(),
                                summary.removed
                            ));
                        }
                        Some(summary)
                    }
                    Err(e) => {
                        self.error = Some(format!(
                            "Photos synced. Could not compare with the saved catalog: {e}"
                        ));
                        None
                    }
                };
                let now = Instant::now();
                self.last_sync = Some(now);
                self.sync_problem = None;
                self.coverage = Some(coverage);
                self.next_sync = Some(now + Duration::from_secs(self.prefs.interval_minutes * 60));
                self.store = Some(store);
                self.photos = rows;
                self.catalog_anchor = None;
                if !same {
                    self.catalog_opened();
                }
            }
            Outcome::Opened(dir, manifest, rows) => {
                self.message = format!("Loaded {}", quantity(rows.len(), "result"));
                let check = rows.iter().filter(|r| r.interrupted).count();
                if check > 0 {
                    self.message.push_str(&format!(
                        "  ·  Recovered an interrupted review. Check {} again.",
                        quantity(check, "result")
                    ));
                }
                self.loaded(dir, *manifest, rows);
            }
            Outcome::Completed(dir, s) => {
                if !dir.join("luxor-job.json").exists() {
                    self.page = Page::Catalog;
                    self.message = "Stopped before processing".into();
                    return Ok(());
                }
                let (manifest, rows) = review::open(&dir)?;
                self.prefs.remember_color(&manifest.preset);
                self.loaded(dir, manifest, rows);
                self.message = format!(
                    "{}  ·  {} of {} ready  ·  {} with warnings  ·  {} failed",
                    if s.stopped {
                        "Paused batch saved"
                    } else {
                        "Batch complete"
                    },
                    s.saved,
                    s.total,
                    s.warned,
                    s.failed
                );
            }
            Outcome::Exported(dir) => {
                self.message = format!("Approved images saved to {}", dir.display());
                self.dialog = Some(Dialog::Saved(dir));
            }
            Outcome::Editor(e) => {
                self.retouch = Some(Retouch::new(*e, &self.ctx));
                self.message =
                    "Paint directly on the native cutout. Original files stay unchanged.".into();
                self.zoom = 1.;
                self.pan = egui::Vec2::ZERO;
            }
            Outcome::Edited(row) => {
                self.review_selection = Default::default();
                if let Some(r) = self
                    .rows
                    .iter_mut()
                    .find(|r| r.item.index == row.item.index)
                {
                    *r = *row;
                }
                self.retouch = None;
                self.zoom = 1.;
                self.pan = egui::Vec2::ZERO;
                self.message = "Mask saved. Check the result before approval.".into();
            }
            Outcome::Reviewed(rows, mark, count) => {
                self.rows = rows;
                self.review_selection = Default::default();
                self.message = format!(
                    "{mark:?} {}. Decisions saved to this batch.",
                    quantity(count, "result")
                );
            }
            Outcome::Report(path) => {
                self.message = format!("Catalog report saved to {}", path.display())
            }
        }
        Ok(())
    }
    fn catalog_opened(&mut self) {
        self.catalog_anchor = None;
        self.thumbs = Thumbs::new(&self.ctx);
        self.gallery_scope = super::GalleryScope::All;
        self.page = Page::Catalog;
        self.search.clear();
        self.filter = Filter::All;
        self.detail = None;
    }
    pub(super) fn events(&mut self) {
        self.thumbs.update(&self.ctx);
        while let Some(task) = &self.task {
            match task.rx.try_recv() {
                Ok(Event::Text(m)) => self.message = m,
                Ok(Event::Progress(a, b)) => self.progress = Some((a, b)),
                Ok(Event::Started(folder)) => {
                    self.review_selection = Default::default();
                    self.remember(&folder);
                    self.folder = Some(folder);
                    self.manifest = None;
                    self.rows.clear();
                    self.page = Page::Review;
                    self.filter = Filter::All;
                    self.search.clear();
                    self.detail = None;
                }
                Ok(Event::StoreStarted(store)) => {
                    self.clear_store();
                    self.store = Some(store);
                    self.photos.clear();
                    self.catalog_opened();
                }
                Ok(Event::Photo(row)) => self.photos.push(*row),
                Ok(Event::Row(row)) => self.rows.push(*row),
                Ok(Event::Done(result)) => {
                    let kind = task.kind;
                    self.task = None;
                    self.progress = None;
                    if let Err(e) = result.and_then(|out| self.finish(out)) {
                        let msg = format!("{e:#}");
                        let stopped = msg == "Stopped" || msg == "Sync stopped";
                        if kind == Kind::Preview {
                            self.message = if stopped {
                                "Preview stopped"
                            } else {
                                "Preview unavailable"
                            }
                            .into();
                            if !stopped
                                && matches!(self.dialog, Some(Dialog::Run | Dialog::Reprocess))
                            {
                                self.dialog_error =
                                    Some(format!("Could not preview this photo: {msg}"));
                            }
                            break;
                        }
                        if kind == Kind::RenewAdmin {
                            // A failed verification belongs to the proposed
                            // credential. Preserve the active session's status
                            // and schedule, including an existing pause.
                            self.message =
                                "Admin access unchanged. Previous session retained.".into();
                            if !stopped {
                                self.error = Some(format!(
                                    "Could not verify the new Admin token. The previous session and sync schedule are unchanged.\n\n{msg}"
                                ));
                            }
                            break;
                        }
                        if kind == Kind::Shop {
                            self.next_sync = None;
                            if self.store.is_some() && !stopped {
                                self.sync_problem = Some(msg.clone());
                                if e.is::<TemporaryFailure>() && self.prefs.auto_sync {
                                    self.next_sync = Some(
                                        Instant::now()
                                            + Duration::from_secs(self.prefs.interval_minutes * 60),
                                    );
                                    self.message = format!(
                                        "Shopify refresh failed. Retrying in {} min. See Manage store.",
                                        self.prefs.interval_minutes
                                    );
                                    break;
                                }
                            }
                        }
                        if kind == Kind::Batch && self.rows.is_empty() {
                            self.page = Page::Catalog;
                        }
                        self.message = if stopped {
                            if kind == Kind::Shop && self.store.is_some() {
                                "Sync paused. Select Sync now to complete this catalog.".into()
                            } else {
                                "Operation stopped".into()
                            }
                        } else {
                            self.error = Some(msg);
                            "Could not complete the operation".into()
                        };
                    }
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if task.kind == Kind::Shop {
                        self.next_sync = None;
                    }
                    self.task = None;
                    self.progress = None;
                    self.error=Some("The background operation stopped unexpectedly. Your original files are unchanged.".into());
                    break;
                }
            }
        }
        if !self.exit_after_work
            && let Some(store) = self.store.clone()
            && self.prefs.auto_sync
            && let Some(next) = self.next_sync
        {
            if Instant::now() >= next {
                if !self.busy()
                    && self.dialog.is_none()
                    && self.detail.is_none()
                    && self.error.is_none()
                {
                    self.sync(store)
                } else {
                    self.ctx.request_repaint_after(Duration::from_secs(5));
                }
            } else {
                self.ctx
                    .request_repaint_after(next.saturating_duration_since(Instant::now()));
            }
        }
    }
    pub(super) fn change_preset(&mut self, preset: Preset) {
        self.catalog_anchor = None;
        self.prefs.remember_color(&preset);
        self.prefs.preset = preset;
        for row in &mut self.photos {
            row.reassess(&self.prefs.preset);
        }
        self.save_prefs();
        if self.page == Page::Catalog {
            self.filter = Filter::All;
        }
        self.message = "Catalog checked against the new standard".into();
        self.dialog = None;
    }
    pub(super) fn prepare_model(&mut self) {
        let options = self.model_draft.clone();
        self.start(Kind::Model, "Checking the model…", move |w| {
            ensure!(options.adapter.is_none(), "Adapters require a batch");
            let result =
                crate::model::Engine::load_controlled(&options, &w.ctrl, &mut |s| w.message(s));
            w.ready()?;
            Ok(Outcome::Prepared(result?.identity.name))
        });
    }
    pub(super) fn choose_model(&mut self) {
        self.options = self.model_draft.clone();
        if matches!(self.options.model.as_str(), "alpha" | "frame")
            || self.options.adapter.is_some()
        {
            self.options.device = Device::Cpu;
        }
        self.model_label = self.options.display_name();
        self.prefs.remember_model(&self.options);
        self.save_prefs();
        self.dialog = None;
        self.message = "Local processing settings updated".into();
    }
}

pub(super) fn pick_files() -> Option<Vec<PathBuf>> {
    rfd::FileDialog::new()
        .set_title("Add images")
        .add_filter("Images", imaging::EXTENSIONS)
        .pick_files()
}
pub(super) fn show_folder(path: &Path) -> Result<()> {
    let path = path.canonicalize()?;
    ensure!(path.is_dir(), "Folder not found");
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener).arg(path).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_custom_colors_are_local_bounded_and_unique() {
        let mut preferences: Prefs = serde_json::from_str("{}").unwrap();
        for value in [1, 2, 3, 4, 5, 6, 4, 255, 0] {
            preferences.remember_color(&Preset {
                background: Some([value; 3]),
                ..Default::default()
            });
        }
        preferences.remember_color(&Preset::default());
        assert_eq!(preferences.recent_colors, [4, 6, 5, 3, 2].map(|c| [c; 3]));
        let saved = serde_json::to_string(&preferences).unwrap();
        let loaded: Prefs = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.recent_colors, preferences.recent_colors);
        assert_eq!(loaded.preset.background, None);
    }

    #[test]
    fn admin_renewal_only_replaces_the_active_session_after_a_complete_sync() {
        fn finish(app: &mut App) {
            let start = Instant::now();
            assert!(app.busy() && app.can_review());
            while app.busy() {
                assert!(start.elapsed() < Duration::from_secs(10));
                app.events();
                thread::sleep(Duration::from_millis(5));
            }
        }
        let (store, tmp, check_requests) = crate::shopify::wire_tests::admin_renewals();
        let mut app = App::new(egui::Context::default(), Prefs::default(), vec![], None);
        app.sync(store.clone());
        finish(&mut app);
        assert!(app.error.is_none() && tmp.path().join("admin-comparison.json").is_file());
        let next = app.next_sync.unwrap();
        let last = app.last_sync;
        app.photos[0].selected = true;
        app.renew_admin(&store, "rejected".into()).unwrap();
        finish(&mut app);
        assert!(app.error.take().unwrap().contains("previous session"));
        assert!(app.photos[0].selected && app.sync_problem.is_none());
        assert_eq!((app.next_sync, app.last_sync), (Some(next), last));

        // An already scheduled refresh still uses the original token.
        app.next_sync = Some(Instant::now());
        app.events();
        finish(&mut app);
        assert!(app.error.is_none() && app.photos[0].selected);
        app.renew_admin(&store, "accepted".into()).unwrap();
        finish(&mut app);
        assert!(app.error.is_none() && app.photos[0].selected);
        assert_eq!(app.photos[0].listing.as_ref().unwrap().revision, "2");
        for _ in 0..2 {
            app.next_sync = Some(Instant::now());
            app.events();
            finish(&mut app);
        }
        // The replacement eventually expires. A rejected renewal cannot
        // unpause a connection or hide the last refresh error.
        let problem = app.sync_problem.clone().unwrap();
        assert!(app.next_sync.is_none());
        let active = app.store.clone().unwrap();
        app.renew_admin(&active, "rejected".into()).unwrap();
        finish(&mut app);
        assert_eq!(app.sync_problem, Some(problem));
        assert!(app.next_sync.is_none() && app.photos[0].selected);
        check_requests();
    }

    #[test]
    fn cancelled_admin_renewal_preserves_the_pending_refresh() {
        let mut app = App::new(egui::Context::default(), Prefs::default(), vec![], None);
        app.store = Some(Store::new("example", "test-only-token".into()).unwrap());
        let next = Instant::now() + Duration::from_secs(60);
        app.next_sync = Some(next);
        for message in [Some("Stopped"), Some("Sync stopped"), None] {
            let (tx, rx) = mpsc::channel();
            app.task = Some(Task {
                kind: Kind::RenewAdmin,
                ctrl: Controls::default(),
                rx,
            });
            if let Some(text) = message {
                tx.send(Event::Done(Box::new(Err(anyhow::Error::msg(text)))))
                    .unwrap();
            }
            drop(tx);
            app.events();
            assert_eq!(app.next_sync, Some(next));
            assert!(!app.busy() && app.store.is_some() && app.sync_problem.is_none());
            assert_eq!(app.error.is_some(), message.is_none());
        }
    }

    #[test]
    fn model_and_sync_settings_survive_reload_without_trusted_programs_or_tokens() {
        let mut prefs: Prefs = serde_json::from_str(r#"{"source":"model.json"}"#).unwrap();
        assert!(prefs.options(None).keep_alpha && prefs.auto_sync && prefs.group_shared);
        let model = Options {
            model: "hf://publisher/foreground@v1/model.onnx".into(),
            device: Device::Cuda,
            threads: 3,
            keep_alpha: false,
            ..Default::default()
        };
        prefs.remember_model(&model);
        prefs.auto_sync = false;
        prefs.interval_minutes = 30;
        prefs.group_shared = false;
        prefs.remember_model(&Options {
            adapter: Some("/test/executable".into()),
            ..Default::default()
        });
        prefs.remember_model(&Options {
            model: "https://example.com/model.onnx?token=private".into(),
            ..Default::default()
        });
        let json = serde_json::to_string(&prefs).unwrap();
        assert!(!json.contains("executable") && !json.contains("token"));
        let loaded: Prefs = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.options(None), model);
        assert_eq!(loaded.options(Some("alpha".into())).device, Device::Cpu);
        assert_eq!(
            loaded.options(Some("model.json".into())).device,
            Device::Cpu
        );
        assert!(!loaded.auto_sync && !loaded.group_shared);
        assert_eq!(loaded.interval_minutes, 30);
    }
    #[test]
    fn auto_connect_only_uses_an_explicitly_remembered_public_domain() {
        let mut settings = Prefs::default();
        assert!(settings.startup_store().is_none());
        let store = Store::published("Example").unwrap();
        settings.remember_store(&store, true);
        let next: Prefs = serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        let saved = next.startup_store().unwrap();
        assert_eq!(saved.domain(), "example.myshopify.com");
        assert!(!saved.admin());
        settings.remember_store(&store, false);
        assert!(settings.startup_store().is_none());
        settings.remember_store(
            &Store::new("merchant", "test-only-token".into()).unwrap(),
            true,
        );
        assert!(settings.startup_store().is_none());
        let data = serde_json::to_string(&settings).unwrap();
        assert!(!data.contains("merchant") && !data.contains("test-only-token"));
    }
    #[test]
    fn generated_batch_folders_have_readable_history_titles() {
        assert_eq!(
            history_title(Path::new("Luxor-1704067200000")),
            "01 Jan 2024 00:00:00 UTC"
        );
        for name in [
            "team photos",
            "Luxor-favorites",
            "Luxor-18446744073709551615",
        ] {
            assert_eq!(history_title(Path::new(name)), name);
        }
    }
    #[test]
    fn rechecking_a_folder_updates_existing_rows_and_keeps_only_unchanged_selections() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("example.png");
        let read = || Photo::read(Ok(Input::local(file.clone())), None, &Preset::default());
        let original = image::RgbaImage::from_pixel(8, 9, image::Rgba([1, 2, 3, 200]));
        original.save(&file).unwrap();
        let mut rows = vec![read()];
        rows[0].selected = true;
        let pin = rows[0].input.as_ref().unwrap().source_sha256.clone();
        assert_eq!(pin, Some(crate::hub::digest(&file).unwrap()));
        assert_eq!(merge_local(&mut rows, vec![read()]), 0);
        assert!(rows[0].selected);
        image::RgbaImage::new(20, 11).save(&file).unwrap();
        assert_eq!(merge_local(&mut rows, vec![read()]), 1);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].selected);
        assert_eq!(rows[0].inspection.as_ref().unwrap().dimensions, [20, 11]);
        assert_ne!(rows[0].input.as_ref().unwrap().source_sha256, pin);
        rows[0].selected = true;
        fs::remove_file(&file).unwrap();
        assert_eq!(merge_local(&mut rows, vec![read()]), 1);
        assert!(!rows[0].selected && !rows[0].eligible());
        original.save(&file).unwrap();
        assert_eq!(merge_local(&mut rows, vec![read()]), 0);
        assert!(rows[0].eligible() && !rows[0].selected);
    }
}
