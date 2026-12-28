//! Each operation owns its inputs. Workers can only update the UI via events.
use super::{App, Dialog, Filter, Page, detail::Retouch, thumbs::Thumbs};
use crate::{
    app_data,
    audit::{Audit, Inspection, Status},
    batch::{self, Controls, Input, Job, Manifest, Progress, Summary},
    brush::Editor,
    imaging,
    model::{Device, Options},
    preset::Preset,
    review::{self, Entry},
    shopify::{Listing, Store, SyncImages},
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Prefs {
    pub preset: Preset,
    pub folder: PathBuf,
    pub recent: Vec<PathBuf>,
    pub source: Option<String>,
}
impl Prefs {
    pub fn load() -> Self {
        let mut prefs = app_data()
            .ok()
            .and_then(|d| fs::read(d.join("desktop.json")).ok())
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .unwrap_or_default();
        if prefs.preset.bounds().is_err() {
            prefs.preset = Preset::default()
        }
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
        fs::create_dir_all(&dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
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
}
impl Photo {
    fn read(input: Result<Input>, listing: Option<Listing>, preset: &Preset) -> Self {
        let error = input.as_ref().err().map(|e| format!("{e:#}"));
        let input = input.ok();
        let measure = input
            .as_ref()
            .map(|i| Inspection::read(&i.path, preset.background).map(|pair| pair.0));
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
                s.handle.contains(search)
                    || s.product_id.contains(search)
                    || s.media_id.contains(search)
            })
    }
    pub fn reassess(&mut self, p: &Preset) {
        if let Some(info) = &self.inspection
            && let Ok(audit) = info.compare(p)
        {
            self.audit = audit
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Scan,
    Shop,
    Batch,
    Open,
    Export,
    Editor,
    Correction,
    Audit,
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
    Done(Box<Result<Outcome, String>>),
}
enum Outcome {
    Local(Vec<Photo>, bool),
    Synced(Store, Vec<Photo>),
    Completed(PathBuf, Summary),
    Opened(PathBuf, Box<Manifest>, Vec<Entry>),
    Exported(PathBuf),
    Editor(Box<Editor>),
    Edited(Box<Entry>),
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
    fs::create_dir_all(&dir)?;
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
        self.dialog = None;
        thread::spawn(move || {
            let result = worker(&w).map_err(|e| format!("{e:#}"));
            w.send(Event::Done(Box::new(result)));
        });
        self.ctx.request_repaint();
    }
    pub(super) fn scan(&mut self, paths: Vec<PathBuf>, append: bool, demo: bool) {
        if self.busy() {
            return;
        }
        let p = self.prefs.preset.clone();
        self.start(Kind::Scan, "Checking product photos…", move |w| {
            let paths = if demo {
                sample_files()?
            } else {
                batch::discover(&paths)?
            };
            let total = paths.len();
            let mut rows = Vec::with_capacity(total);
            for (i, path) in paths.into_iter().enumerate() {
                w.ready()?;
                let input = Input::local(path);
                w.message(format!("Checking {}  ·  {} / {total}", input.label, i + 1));
                rows.push(Photo::read(Ok(input), None, &p));
                w.step(i + 1, total);
            }
            Ok(Outcome::Local(rows, append))
        });
    }
    pub(super) fn sync(&mut self, store: Store) {
        let initial = self.store.is_none();
        let cached: HashMap<_, _> = if self
            .store
            .as_ref()
            .is_some_and(|s| s.domain() == store.domain())
        {
            self.photos
                .iter()
                .filter_map(|row| row.listing.as_ref().map(|l| (l.key(), row.clone())))
                .collect()
        } else {
            HashMap::new()
        };
        let preset = self.prefs.preset.clone();
        self.start(Kind::Shop, "Connecting to Shopify…", move |w| {
            let listings = store.catalog(&w.ctrl, |n| {
                w.message(format!("Reading product listings  ·  {n} photos"))
            })?;
            let mut images = SyncImages::new(&store, preset.background);
            let count = listings.len();
            let mut rows = Vec::with_capacity(count);
            if initial {
                w.send(Event::StoreStarted(store.clone()));
            }
            for (i, item) in listings.into_iter().enumerate() {
                w.ready()?;
                if let Some(old) = cached.get(&item.key())
                    && old.eligible()
                    && old.listing.as_ref() == Some(&item)
                    && old.input.as_ref().is_some_and(|p| p.path.is_file())
                {
                    rows.push(old.clone());
                } else {
                    w.message(format!("Checking {}  ·  {} / {count}", item.title, i + 1));
                    let photo = match images.check(&item, &w.ctrl) {
                        Ok((input, inspection)) => Photo {
                            input: Some(input),
                            listing: Some(item),
                            audit: inspection.compare(&preset)?,
                            inspection: Some(inspection),
                            selected: false,
                        },
                        Err(e) => Photo::read(Err(e), Some(item), &preset),
                    };
                    w.ready()?;
                    if initial {
                        w.send(Event::Photo(Box::new(photo.clone())));
                    }
                    rows.push(photo);
                }
                if (i + 1) % 10 == 0 || i + 1 == count {
                    w.step(i + 1, count);
                }
            }
            Ok(Outcome::Synced(store, rows))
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
        let inputs = if self.group_shared {
            batch::group_shared(inputs)
        } else {
            inputs
        };
        let preset = self.prefs.preset.clone();
        let parent = self.prefs.folder.clone();
        let old = self.folder.clone();
        self.start(Kind::Batch, "Preparing your batch…", move |w| {
            let job = if resume {
                Job::resume_local(&old.context("Select a batch first")?)?
            } else {
                let output = batch::unique_dir(&parent)?;
                Job {
                    inputs,
                    preset,
                    options,
                    output,
                    resume: false,
                }
            };
            let folder = job.output.clone();
            let n = job.inputs.len();
            w.send(Event::Started(folder.clone()));
            let summary = job.run(&w.ctrl, |progress| match progress {
                Progress::Message(m) => w.message(m),
                Progress::Item(item) => {
                    w.step(item.index + 1, n);
                    w.send(Event::Row(Box::new((*item).into())));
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
            move |_| {
                Ok(Outcome::Exported(review::export_approved(
                    &folder, &rows, &parent,
                )?))
            },
        );
    }
    pub(super) fn report(&mut self, path: PathBuf) {
        let rows = self.photos.clone();
        let preset = self.prefs.preset.clone();
        self.start(Kind::Audit, "Writing catalog report…", move |_| {
            batch::write_new(&path, |file| {
                let images=rows.into_iter().map(|r|serde_json::json!({
                    "title":r.title(),"input":r.input,"inspection":r.inspection,"audit":r.audit
                })).collect::<Vec<_>>();
                serde_json::to_writer_pretty(
                    file,
                    &serde_json::json!({"preset":preset,"images":images}),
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
        self.save_prefs();
    }
    pub(super) fn save_prefs(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.error = Some(format!("Saving preferences: {e:#}"));
        }
    }
    fn loaded(&mut self, folder: PathBuf, manifest: Manifest, rows: Vec<Entry>) {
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
    fn finish(&mut self, out: Outcome) -> Result<()> {
        match out {
            Outcome::Local(rows, append) => {
                if !append || self.store.is_some() {
                    self.photos.clear();
                }
                self.store = None;
                self.next_sync = None;
                let mut have: BTreeSet<_> = self
                    .photos
                    .iter()
                    .filter_map(|r| r.input.as_ref().map(|i| i.path.clone()))
                    .collect();
                for r in rows {
                    if r.input
                        .as_ref()
                        .is_some_and(|i| have.insert(i.path.clone()))
                    {
                        self.photos.push(r);
                    }
                }
                self.catalog_opened();
                self.message = format!(
                    "Checked {} photos against your image standards",
                    self.photos.len()
                );
            }
            Outcome::Synced(store, rows) => {
                let same = self
                    .store
                    .as_ref()
                    .is_some_and(|s| s.domain() == store.domain());
                let errors = rows.iter().filter(|row| !row.eligible()).count();
                self.message = format!(
                    "{}  ·  {} photos synced  ·  {errors} unavailable",
                    store.domain(),
                    rows.len() - errors
                );
                self.next_sync =
                    Some(Instant::now() + Duration::from_secs(self.interval_minutes * 60));
                self.store = Some(store);
                self.photos = rows;
                if !same {
                    self.catalog_opened();
                }
            }
            Outcome::Opened(dir, manifest, rows) => {
                self.message = format!("Loaded {} results", rows.len());
                self.loaded(dir, *manifest, rows);
            }
            Outcome::Completed(dir, s) => {
                if !dir.join("luxor-job.json").exists() {
                    self.page = Page::Catalog;
                    self.message = "Stopped before processing".into();
                    return Ok(());
                }
                let (manifest, rows) = review::open(&dir)?;
                self.loaded(dir, manifest, rows);
                self.message = format!(
                    "{}  ·  {} of {} ready  ·  {} warnings  ·  {} failed",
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
                self.message = "Saved a new revision. Check it before approval.".into();
            }
            Outcome::Report(path) => {
                self.message = format!("Catalog report saved to {}", path.display())
            }
        }
        Ok(())
    }
    fn catalog_opened(&mut self) {
        self.thumbs = Thumbs::new(&self.ctx);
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
                    self.folder = Some(folder);
                    self.manifest = None;
                    self.rows.clear();
                    self.page = Page::Review;
                    self.filter = Filter::All;
                    self.search.clear();
                    self.detail = None;
                }
                Ok(Event::StoreStarted(store)) => {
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
                    let res = match *result {
                        Ok(out) => self.finish(out).map_err(|e| format!("{e:#}")),
                        Err(e) => Err(e),
                    };
                    if let Err(msg) = res {
                        if kind == Kind::Shop {
                            self.next_sync = None;
                        }
                        if kind == Kind::Batch && self.rows.is_empty() {
                            self.page = Page::Catalog;
                        }
                        self.message = if msg == "Stopped" || msg == "Sync stopped" {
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
                    self.task = None;
                    self.error=Some("The background operation stopped unexpectedly. Your original files are unchanged.".into());
                    break;
                }
            }
        }
        if let Some(store) = self.store.clone()
            && self.auto_sync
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
        self.prefs.preset = preset;
        for row in &mut self.photos {
            row.reassess(&self.prefs.preset);
        }
        self.save_prefs();
        self.filter = Filter::All;
        self.message = "Catalog checked against the new standard".into();
        self.dialog = None;
    }
    pub(super) fn choose_model(&mut self) {
        self.options = self.model_draft.clone();
        if matches!(self.options.model.as_str(), "alpha" | "frame")
            || self.options.adapter.is_some()
        {
            self.options.device = Device::Cpu;
        }
        self.prefs.source = if self.options.adapter.is_none() && !self.options.model.contains('?') {
            Some(self.options.model.clone())
        } else {
            None
        };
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
