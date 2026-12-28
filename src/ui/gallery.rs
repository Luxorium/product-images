use super::{
    App, Dialog, Filter, Page,
    thumbs::Thumbs,
    widgets::*,
    work::{Kind, Photo, show_folder},
};
use crate::{
    audit::Status,
    model::Options,
    preset::{Preset, Size},
    review::{Entry, Mark},
};
use eframe::egui::{self, Frame, *};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub(super) struct State(pub &'static str, pub &'static str, pub Color32, pub Color32);
pub(super) fn audit_status(photo: &Photo) -> State {
    if !photo.eligible() {
        return State(BROKEN, "Unavailable", RED, ROSE);
    }
    match photo.audit.status {
        Status::Meets => State(GOOD, "Meets standard", GREEN, SEA),
        Status::NeedsWork => State(WAND, "Needs processing", WARN, PEACH),
        Status::Review => State(EYE, "Check manually", BLUE, ICE),
    }
}
pub(super) fn review_status(r: &Entry) -> State {
    if r.item.error.is_some() {
        return State(WARNING, "Failed", RED, ROSE);
    }
    match r.mark {
        Mark::Flagged => State(FLAG, "Flagged", RED, ROSE),
        Mark::Approved => State(GOOD, "Approved", GREEN, SEA),
        Mark::Pending if r.warning() => State(WARNING, "Check result", WARN, PEACH),
        Mark::Pending if r.edit.is_some() => State(EDIT, "Corrected", GREEN, SEA),
        Mark::Pending => State(EYE, "To review", BLUE, ICE),
    }
}
pub(super) fn model_name(o: &Options) -> String {
    if o.adapter.is_some() {
        return "Local adapter".into();
    }
    match o.model.as_str() {
        "birefnet" => "BiRefNet Lite".into(),
        "alpha" => "Use transparency".into(),
        "frame" => "Keep background".into(),
        "modnet" => "MODNet".into(),
        s => Path::new(s)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
    }
}
pub(super) fn size_text(p: &Preset) -> String {
    match p.subject {
        Size::Longest(n) => format!("{n} px subject"),
        Size::Percent(n) => format!("{n}% fill"),
        Size::Fit([w, h]) => format!("Fit {w} × {h}"),
    }
}
pub(super) fn layout_text(p: &Preset) -> String {
    format!(
        "{} × {}  ·  {}  ·  {}",
        p.canvas[0],
        p.canvas[1],
        size_text(p),
        p.format.suffix().to_uppercase()
    )
}

fn page_title(ui: &mut Ui, title_text: &str, subtitle: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.;
        ui.label(title(title_text, 28.));
        ui.label(muted(subtitle));
    });
}
fn search(ui: &mut Ui, value: &mut String) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.label(glyph(SEARCH, 17., MUTED));
        ui.add(
            TextEdit::singleline(value)
                .hint_text("Search images")
                .desired_width(152.)
                .margin(Margin::symmetric(8, 7)),
        );
        if !value.is_empty() && flat(ui, X, "").on_hover_text("Clear search").clicked() {
            value.clear();
        }
    });
}

impl App {
    pub(super) fn catalog(&mut self, ui: &mut Ui) {
        let subtitle = self
            .store
            .as_ref()
            .map(|s| format!("{}  ·  {} photos", s.domain(), self.photos.len()))
            .unwrap_or_else(|| {
                if self.photos.is_empty() {
                    "Local files and Shopify listings".into()
                } else {
                    format!("Local files  ·  {} photos", self.photos.len())
                }
            });
        ui.horizontal(|ui| {
            page_title(ui, "Catalog", &subtitle);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.busy(), |ui| {
                    if let Some(store) = self.store.clone() {
                        if primary(ui, SYNC, "Sync now").clicked() {
                            self.sync(store);
                        }
                        if button(ui, SHOP, "Manage store").clicked() {
                            self.modal(Dialog::Connect);
                        }
                    } else {
                        if primary(ui, PLUS, "Add images").clicked() {
                            self.modal(Dialog::Import);
                        }
                        if button(ui, SHOP, "Connect Shopify").clicked() {
                            self.modal(Dialog::Connect);
                        }
                    }
                    if !self.photos.is_empty() {
                        if tool(ui, EXPORT, "Export a JSON standards report").clicked()
                            && let Some(p) = rfd::FileDialog::new()
                                .set_file_name("image-audit.json")
                                .save_file()
                        {
                            self.report(p);
                        }
                        if self.store.is_none()
                            && tool(ui, TRASH, "Clear this catalog view").clicked()
                        {
                            self.modal(Dialog::Clear);
                        }
                    }
                });
            });
        });
        ui.add_space(12.);
        if self.photos.is_empty() {
            self.welcome_view(ui);
            return;
        }
        self.settings_strip(ui);
        ui.add_space(6.);
        let mut counts = [0; 3];
        for p in &self.photos {
            counts[match p.audit.status {
                Status::NeedsWork => 0,
                Status::Meets => 1,
                Status::Review => 2,
            }] += 1;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            for (f, label, n) in [
                (Filter::All, "All", self.photos.len()),
                (Filter::Needs, "Needs processing", counts[0]),
                (Filter::Meets, "Meets standard", counts[1]),
                (Filter::Manual, "Check manually", counts[2]),
            ] {
                if chip(ui, &format!("{label}  {n}"), self.filter == f).clicked() {
                    self.filter = f;
                }
            }
            search(ui, &mut self.search);
        });
        let term = self.search.trim().to_lowercase();
        let visible: Vec<_> = self
            .photos
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                (match self.filter {
                    Filter::Needs => p.audit.status == Status::NeedsWork,
                    Filter::Meets => p.audit.status == Status::Meets,
                    Filter::Manual => p.audit.status == Status::Review,
                    _ => true,
                }) && p.matches(&term)
            })
            .map(|(i, _)| i)
            .collect();
        let selected = self.selected();
        let eligible = visible
            .iter()
            .filter(|&&i| self.photos[i].eligible())
            .count();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!self.busy(), |ui| {
                let mut all = eligible > 0
                    && visible
                        .iter()
                        .all(|&n| !self.photos[n].eligible() || self.photos[n].selected);
                if ui
                    .checkbox(&mut all, format!("Select visible ({eligible})"))
                    .changed()
                {
                    for &i in &visible {
                        self.photos[i].selected = all && self.photos[i].eligible();
                    }
                }
                if flat(ui, WAND, "Select needs processing").clicked() {
                    for row in &mut self.photos {
                        row.selected = false;
                    }
                    for &n in &visible {
                        let p = &mut self.photos[n];
                        p.selected = p.eligible() && p.audit.status == Status::NeedsWork;
                    }
                }
                if selected > 0 && flat(ui, X, "Clear").clicked() {
                    for p in &mut self.photos {
                        p.selected = false;
                    }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.busy() && selected > 0, |ui| {
                    if primary(ui, PLAY, &format!("Process selected  ({selected})")).clicked() {
                        self.modal(Dialog::Run);
                    }
                });
            });
        });
        ui.add_space(2.);
        if visible.is_empty() {
            empty(
                ui,
                "No images match this filter",
                "Try a different search or status.",
            );
            return;
        }
        let mut action = None;
        grid(ui, ("catalog", self.filter), &visible, |ui, n, rect| {
            let photo = &self.photos[n];
            let path = photo.input.as_ref().map(|i| i.path.as_path());
            let caption = photo
                .inspection
                .as_ref()
                .map(|v| {
                    format!(
                        "{} × {}  ·  {}",
                        v.dimensions[0],
                        v.dimensions[1],
                        v.format.to_uppercase()
                    )
                })
                .unwrap_or_else(|| "File unavailable".into());
            let hint = if photo.audit.reasons.is_empty() {
                "Matches the measurable image standards".into()
            } else {
                photo.audit.reasons.join("\n")
            };
            let cell = Cell {
                title: photo.title(),
                subtitle: caption,
                photo: path,
                status: audit_status(photo),
                selected: photo.selected,
                hint,
                review: false,
            };
            if let Some(a) = cell.show(ui, n, rect, &mut self.thumbs) {
                action = Some((n, a));
            }
        });
        if let Some((n, a)) = action
            && !self.busy()
        {
            if a == Click::Select && self.photos[n].eligible() {
                self.photos[n].selected = !self.photos[n].selected;
            } else {
                self.modal(Dialog::Inspect(n));
            }
        }
    }
    fn settings_strip(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        Frame::new()
            .fill(WHITE)
            .inner_margin(Margin::symmetric(11, 7))
            .corner_radius(12)
            .stroke(stroke(1., LINE))
            .show(ui, |ui| {
                ui.set_min_width(w - 24.);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!self.busy(), |ui| {
                        if flat(ui, RULES, &layout_text(&self.prefs.preset))
                            .on_hover_text("Change image standards")
                            .clicked()
                        {
                            self.modal(Dialog::Standards);
                        }
                        ui.separator();
                        let model = compact(&model_name(&self.options), 28);
                        if flat(ui, AI, &model)
                            .on_hover_text("Set up local processing")
                            .clicked()
                        {
                            self.modal(Dialog::Model);
                        }
                    });
                    if w > 820. {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let bg = if self.prefs.preset.background.is_none() {
                                "Transparent"
                            } else {
                                "Solid fill"
                            };
                            ui.label(muted(bg));
                            ui.label(glyph(CHECKER, 16., MUTED));
                        });
                    }
                });
            });
    }
    fn welcome_view(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        let h = (ui.available_height() - 78.).max(305.);
        let r = Frame::new()
            .fill(WHITE)
            .corner_radius(18)
            .stroke(stroke(1., LINE))
            .show(ui, |ui| {
                ui.set_min_size(vec2(w - 2., h - 2.));
                ui.vertical_centered(|ui| {
                    let art_h = (h * 0.37).clamp(92., 185.);
                    ui.spacing_mut().item_spacing.y = 5.;
                    ui.add_space(((h - art_h - 176.) * 0.47).max(7.));
                    ui.add(
                        egui::Image::new(&self.welcome)
                            .fit_to_exact_size(vec2(art_h * 920. / 479., art_h)),
                    );
                    ui.add_space(9.);
                    if self.busy() {
                        ui.label(title("Checking your images…", 25.));
                        ui.spinner();
                    } else if self.store.is_some() {
                        ui.label(title("No listing images found", 25.));
                        ui.label(muted("Sync again when photos are available in your store."));
                    } else {
                        ui.label(title("Add your first product photos", 26.));
                        ui.label(
                            RichText::new(
                                "Drop images or folders here, or sync your Shopify catalog.",
                            )
                            .size(15.)
                            .color(MUTED),
                        );
                        ui.add_space(11.);
                        ui.allocate_ui_with_layout(
                            vec2(316., 42.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                if primary(ui, FOLDER, "Open folder").clicked()
                                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                                {
                                    self.scan(vec![dir], false, false);
                                }
                                if button(ui, IMAGES, "Choose images").clicked()
                                    && let Some(paths) = super::work::pick_files()
                                {
                                    self.scan(paths, false, false);
                                }
                            },
                        );
                        if flat(ui, "", "Try the sample catalog").clicked() {
                            self.scan(vec![], false, true);
                        }
                    }
                });
            });
        ui.painter().rect_stroke(
            r.response.rect.shrink(9.),
            13,
            stroke(1., SURFACE),
            StrokeKind::Inside,
        );
        ui.add_space(3.);
        self.settings_strip(ui);
    }

    pub(super) fn review_indices(&self) -> Vec<usize> {
        let query = self.search.trim().to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (match self.filter {
                    Filter::Pending => r.mark == Mark::Pending && r.item.error.is_none(),
                    Filter::Approved => r.mark == Mark::Approved,
                    Filter::Flagged => r.mark == Mark::Flagged,
                    Filter::Warnings => r.warning(),
                    Filter::Failed => r.item.error.is_some(),
                    _ => true,
                }) && (query.is_empty()
                    || r.item.input.label.to_lowercase().contains(&query)
                    || r.item
                        .input
                        .listing
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(&query))
                    || r.item
                        .input
                        .other_listings
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query)))
            })
            .map(|(i, _)| i)
            .collect()
    }
    pub(super) fn mark(&mut self, n: usize, mark: Mark) {
        if self.busy() {
            return;
        }
        let Some(dir) = &self.folder else { return };
        let row = &mut self.rows[n];
        let updated = if row.mark == mark {
            Mark::Pending
        } else {
            mark
        };
        if let Err(e) = row.decide(dir, updated, row.edit.clone()) {
            self.error = Some(format!("{e:#}"));
        } else {
            self.message = format!("{}   ·   {:?}", row.item.input.label, updated);
        }
    }
    pub(super) fn review(&mut self, ui: &mut Ui) {
        let approved = self
            .rows
            .iter()
            .filter(|r| r.mark == Mark::Approved)
            .count();
        let failed = self.rows.iter().filter(|r| r.item.error.is_some()).count();
        let flagged = self.rows.iter().filter(|r| r.mark == Mark::Flagged).count();
        let warnings = self.rows.iter().filter(|r| r.warning()).count();
        let pending = self.rows.len() - approved - failed - flagged;
        let running = self.task.as_ref().is_some_and(|t| t.kind == Kind::Batch);
        let summary = if running {
            "Processing locally…".into()
        } else if !self.rows.is_empty() {
            format!(
                "{} {}  ·  {approved} approved  ·  {flagged} flagged",
                self.rows.len(),
                if self.rows.len() == 1 {
                    "result"
                } else {
                    "results"
                }
            )
        } else {
            "Compare, correct and approve your exports".into()
        };
        ui.horizontal(|ui| {
            page_title(ui, "Review", &summary);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.busy(), |ui| {
                    ui.add_enabled_ui(approved > 0, |ui| {
                        if primary(ui, EXPORT, &format!("Export approved  ({approved})")).clicked()
                            && let Some(parent) = rfd::FileDialog::new()
                                .set_title("Choose destination for approved images")
                                .pick_folder()
                        {
                            self.export_approved(parent);
                        }
                    });
                    if let Some(folder) = self.folder.clone()
                        && button(ui, FOLDER, "Show files").clicked()
                    {
                        self.open_folder(&folder);
                    }
                    if tool(ui, HISTORY, "Open another batch").clicked() {
                        self.switch(Page::History);
                    }
                });
            });
        });
        ui.add_space(11.);
        if let Some(manifest) = &self.manifest {
            let stopped = self.rows.len() < manifest.inputs.len() || failed > 0;
            let model = compact(&manifest.model.name, 24);
            let layout = layout_text(&manifest.preset);
            ui.horizontal_wrapped(|ui| {
                badge(ui, AI, &model, GREEN, SEA);
                ui.label(muted(layout));
                if stopped && !self.busy() && button(ui, PLAY, "Resume / retry").clicked() {
                    self.modal(Dialog::Resume);
                }
                if !self.busy()
                    && self.rows.len() > failed
                    && flat(ui, STACK, "Reuse cutouts")
                        .on_hover_text(
                            "Start a new catalog from the latest full-resolution cutouts",
                        )
                        .clicked()
                {
                    let paths = self
                        .folder
                        .as_ref()
                        .map(|d| {
                            self.rows
                                .iter()
                                .filter_map(|r| r.cutout(d))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    if !paths.is_empty() {
                        self.options = Options::default();
                        self.scan(paths, false, false);
                    }
                }
            });
        }
        if self.rows.is_empty() {
            if running {
                empty(
                    ui,
                    "Preparing the first photo",
                    "Results will appear here as they finish.",
                );
            } else {
                empty(
                    ui,
                    "Your review queue is empty",
                    "Process images from the catalog or open a saved batch.",
                );
                ui.vertical_centered(|ui| {
                    if primary(ui, GRID, "Go to catalog").clicked() {
                        self.switch(Page::Catalog);
                    }
                    if flat(ui, FOLDER, "Open saved batch").clicked() {
                        self.switch(Page::History);
                    }
                });
            }
            return;
        }
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            for (f, label, n) in [
                (Filter::All, "All", self.rows.len()),
                (Filter::Pending, "To review", pending),
                (Filter::Warnings, "Warnings", warnings),
                (Filter::Flagged, "Flagged", flagged),
                (Filter::Approved, "Approved", approved),
                (Filter::Failed, "Failed", failed),
            ] {
                if chip(ui, &format!("{label}  {n}"), self.filter == f).clicked() {
                    self.filter = f;
                }
            }
            search(ui, &mut self.search);
        });
        ui.add_space(4.);
        let ids = self.review_indices();
        if ids.is_empty() {
            empty(ui, "No matching results", "Try another filter.");
            return;
        }
        let Some(folder) = &self.folder else { return };
        let mut action = None;
        grid(ui, ("review", self.filter), &ids, |ui, n, rect| {
            let row = &self.rows[n];
            let path = row.export(folder);
            let subtitle = row
                .geometry()
                .map(|g| {
                    let mut text =
                        format!("{} × {}  ·  {:.2}×", g.trimmed[0], g.trimmed[1], g.scale);
                    if row.edit.is_some() {
                        text.push_str("  ·  Edited")
                    }
                    text
                })
                .unwrap_or_else(|| "View error".into());
            let hint = row.item.error.clone().unwrap_or_else(|| {
                let warnings = row
                    .geometry()
                    .map(|g| g.warnings.join("\n"))
                    .unwrap_or_default();
                if warnings.is_empty() {
                    "Compare with the original".to_owned()
                } else {
                    warnings
                }
            });
            let cell = Cell {
                title: row.item.input.label.clone(),
                subtitle,
                photo: path.as_deref(),
                status: review_status(row),
                selected: false,
                hint,
                review: true,
            };
            if let Some(a) = cell.show(ui, n, rect, &mut self.thumbs) {
                action = Some((n, a));
            }
        });
        if let Some((n, a)) = action
            && !self.busy()
        {
            match a {
                Click::Flag => self.mark(n, Mark::Flagged),
                Click::Approve => self.mark(n, Mark::Approved),
                _ => {
                    self.detail = Some(n);
                    self.zoom = 1.;
                    self.pan = Vec2::ZERO;
                }
            }
        }
    }
    pub(super) fn history(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            page_title(
                ui,
                "Batches",
                "Reopen a batch to continue reviewing or resume processing.",
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.busy(), |ui| {
                    if primary(ui, FOLDER, "Open batch").clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder()
                    {
                        self.open_job(path);
                    }
                });
            });
        });
        ui.add_space(14.);
        if self.prefs.recent.is_empty() {
            empty(
                ui,
                "No recent batches",
                "New batches will appear here. Each batch has its own folder.",
            );
            return;
        }
        let mut open: Option<PathBuf> = None;
        let mut remove = None;
        ScrollArea::vertical().show(ui, |ui| {
            for (n, path) in self.prefs.recent.clone().iter().enumerate() {
                let width = ui.available_width() - 34.;
                card().show(ui, |ui| {
                    ui.set_min_width(width);
                    ui.horizontal(|ui| {
                        ui.label(glyph(LOCAL, 29., GREEN));
                        ui.allocate_ui_with_layout(
                            vec2((width - 275.).max(135.), 50.),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.add(
                                    Label::new(title(
                                        path.file_name().unwrap_or_default().to_string_lossy(),
                                        16.,
                                    ))
                                    .truncate(),
                                );
                                ui.add(Label::new(muted(path.display().to_string())).truncate())
                                    .on_hover_text(path.display().to_string());
                            },
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_enabled_ui(!self.busy(), |ui| {
                                if tool(ui, X, "Forget this shortcut; keep files").clicked() {
                                    remove = Some(n);
                                }
                                if tool(ui, FOLDER, "Show files").clicked()
                                    && let Err(e) = show_folder(path)
                                {
                                    self.error = Some(e.to_string());
                                }
                                if button(ui, EYE, "Review").clicked() {
                                    open = Some(path.clone());
                                }
                            });
                        });
                    });
                });
            }
        });
        if let Some(i) = remove {
            self.prefs.recent.remove(i);
            self.save_prefs();
        }
        if let Some(dir) = open {
            self.open_job(dir);
        }
    }
}

fn empty(ui: &mut Ui, heading: &str, body: &str) {
    ui.add_space((ui.available_height() * 0.22).min(120.));
    ui.vertical_centered(|ui| {
        ui.label(glyph(BOX, 47., GREEN));
        ui.label(title(heading, 23.));
        ui.label(muted(body));
    });
}

fn grid(
    ui: &mut Ui,
    id: (&str, Filter),
    visible: &[usize],
    mut draw: impl FnMut(&mut Ui, usize, Rect),
) {
    let gap = 13.;
    let width = ui.available_width() - 12.;
    let cols = ((width + gap) / 220.).floor().max(2.) as usize;
    let w = (width - gap * (cols as f32 - 1.)) / cols as f32;
    let h = (w * 0.85).min(268.) + 77.;
    ui.spacing_mut().item_spacing.y = gap;
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show_rows(ui, h, visible.len().div_ceil(cols), |ui, rows| {
            for row in rows {
                let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
                for col in 0..cols {
                    if let Some(&i) = visible.get(row * cols + col) {
                        let min = rect.min + vec2((gap + w) * col as f32, 0.);
                        draw(ui, i, Rect::from_min_size(min, vec2(w, h)));
                    }
                }
            }
        });
}

#[derive(PartialEq)]
enum Click {
    Select,
    Open,
    Flag,
    Approve,
}
struct Cell<'a> {
    title: String,
    subtitle: String,
    photo: Option<&'a Path>,
    status: State,
    selected: bool,
    hint: String,
    review: bool,
}
impl Cell<'_> {
    fn show(&self, ui: &mut Ui, n: usize, r: Rect, thumbs: &mut Thumbs) -> Option<Click> {
        let State(icon, label, fg, bg) = self.status;
        let id = ui.id().with(("cell", n));
        let res = ui.interact(r, id, Sense::click()).on_hover_text(&self.hint);
        let hover = res.hovered() || res.has_focus();
        let p = ui.painter();
        let selected = self.selected;
        p.rect_filled(r, 13, WHITE);
        let zone = Rect::from_min_max(r.min + vec2(7., 7.), r.max - vec2(7., 65.));
        p.rect_filled(zone, 9, Color32::from_rgb(240, 243, 242));
        if let Some(path) = self.photo
            && let Some(tex) = thumbs.get(path, false)
        {
            let mut product = zone.shrink(4.);
            product.min.y += 24.;
            paint_texture(p, &tex, fit(product, tex.size_vec2()));
        } else {
            let failed = self.photo.is_none_or(|file| thumbs.failed(file, false));
            p.text(
                zone.center(),
                Align2::CENTER_CENTER,
                if failed { BROKEN } else { PHOTO },
                symbols(29.),
                if failed { RED } else { MUTED },
            );
        }
        let outline = if selected {
            stroke(2., GREEN)
        } else if hover {
            stroke(1.5, Color32::from_rgb(117, 166, 154))
        } else {
            stroke(1., LINE)
        };
        p.rect_stroke(r, 13, outline, StrokeKind::Inside);
        let b = Rect::from_min_size(r.min + vec2(14., 14.), Vec2::splat(22.));
        if !self.review {
            p.rect_filled(b, 6, if selected { GREEN } else { WHITE });
            if selected {
                p.text(
                    b.center(),
                    Align2::CENTER_CENTER,
                    CHECK,
                    symbols(16.),
                    WHITE,
                );
            } else {
                p.rect_stroke(
                    b,
                    6,
                    stroke(1.2, Color32::from_rgb(171, 187, 182)),
                    StrokeKind::Inside,
                );
            }
        }
        let label = combined(icon, label, 12., fg);
        let text = p.layout_job(label);
        let badge = Rect::from_min_size(
            pos2(r.right() - 28. - text.size().x, r.top() + 13.),
            text.size() + vec2(14., 8.),
        );
        p.rect_filled(badge, 7, bg);
        p.galley(badge.min + vec2(7., 4.), text, fg);
        let controls = if self.review && self.photo.is_some() {
            2
        } else {
            1
        };
        let max = (r.width() - 29. - controls as f32 * 32.).max(45.);
        let short = compact(&self.title, (max / 8.) as usize);
        let left = r.left() + 14.;
        let clipped = p.with_clip_rect(
            Rect::from_min_max(pos2(left, r.bottom() - 61.), pos2(left + max, r.bottom()))
                .intersect(p.clip_rect()),
        );
        clipped.text(
            pos2(left, r.bottom() - 41.),
            Align2::LEFT_CENTER,
            short,
            display(15.),
            INK,
        );
        clipped.text(
            pos2(left, r.bottom() - 20.),
            Align2::LEFT_CENTER,
            &self.subtitle,
            FontId::proportional(12.5),
            MUTED,
        );
        let mut pressed = None;
        for index in 0..controls {
            let center = pos2(r.right() - 28. - index as f32 * 32., r.bottom() - 32.);
            let area = Rect::from_center_size(center, Vec2::splat(29.));
            let (s, action, tip, tint) = if controls == 1 {
                (EYE, Click::Open, "View details", GREEN)
            } else if index == 0 {
                (GOOD, Click::Approve, "Toggle approval", GREEN)
            } else {
                (FLAG, Click::Flag, "Toggle flag", RED)
            };
            let color = if self.review && (icon == s) {
                tint
            } else {
                MUTED
            };
            let hit = ui
                .interact(area, id.with(index), Sense::click())
                .on_hover_text(tip);
            if hit.hovered() || hit.has_focus() {
                p.rect_filled(area, 7, if tint == RED { ROSE } else { SEA });
            }
            p.text(
                center,
                Align2::CENTER_CENTER,
                s,
                symbols(20.),
                if hit.hovered() { tint } else { color },
            );
            if hit.clicked() {
                pressed = Some(action);
            }
        }
        pressed.or_else(|| {
            res.clicked().then_some(if self.review {
                Click::Open
            } else {
                Click::Select
            })
        })
    }
}
