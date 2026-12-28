use super::{
    App, Dialog, Filter, GalleryScope, Page,
    order::OrderBy,
    thumbs::Thumbs,
    widgets::*,
    work::{Kind, Photo, history_title, show_folder},
};
use crate::{
    audit::Status,
    preset::{Preset, Size},
    review::{Entry, Mark},
};
use eframe::egui::{self, Frame, *};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Selection {
    pub rows: BTreeSet<usize>,
    pub confirmed: bool,
    anchor: Option<usize>,
}

// Span the filtered order only. A missing anchor starts a new selection.
fn selection_range(rows: &[usize], anchor: Option<usize>, index: usize) -> &[usize] {
    let Some(end) = rows.iter().position(|&n| n == index) else {
        return &[];
    };
    let start = anchor
        .and_then(|a| rows.iter().position(|&i| i == a))
        .unwrap_or(end);
    &rows[start.min(end)..=start.max(end)]
}

impl Selection {
    fn toggle(&mut self, index: usize, shift: bool, eligible: &[usize]) {
        let range = selection_range(eligible, if shift { self.anchor } else { None }, index);
        if range.is_empty() {
            return;
        }
        let add = !self.rows.contains(&index);
        for &i in range {
            if add {
                self.rows.insert(i);
            } else {
                self.rows.remove(&i);
            }
        }
        self.anchor = Some(index);
        self.confirmed = false;
    }
}

#[cfg(test)]
mod selection_tests {
    use super::{Selection, selection_range};
    #[test]
    fn catalog_range_respects_filter_order_and_hidden_anchors() {
        let visible = [35, 2, 9, 6, 8, 10];
        assert_eq!(selection_range(&visible, Some(8), 2), [2, 9, 6, 8]);
        assert_eq!(selection_range(&visible, Some(2), 8), [2, 9, 6, 8]);
        assert_eq!(selection_range(&visible, Some(3), 8), [8]);
        assert_eq!(selection_range(&visible, None, 6), [6]);
        assert!(selection_range(&visible, Some(2), 5).is_empty());
    }
    #[test]
    fn shift_selection_only_spans_matching_pending_rows() {
        let mut group = Selection::default();
        let eligible = [0, 2, 5, 7, 8, 11];
        group.toggle(7, false, &eligible);
        group.toggle(2, true, &eligible);
        assert_eq!(group.rows, [2, 5, 7].into_iter().collect());
        group.toggle(5, true, &eligible);
        group.toggle(6, true, &eligible);
        assert_eq!(group.rows, [7].into_iter().collect());
        group.toggle(11, true, &[7, 8, 11]);
        assert_eq!(group.rows, [7, 11].into_iter().collect());
    }
}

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
    if r.interrupted {
        return State(WARNING, "Recheck", WARN, PEACH);
    }
    match r.mark {
        Mark::Flagged => State(FLAG, "Flagged", RED, ROSE),
        Mark::Approved => State(GOOD, "Approved", GREEN, SEA),
        Mark::Pending if r.mask_warning() => State(WARNING, "Check mask", WARN, PEACH),
        Mark::Pending if r.warning() => State(WARNING, "Check result", WARN, PEACH),
        Mark::Pending if r.edited() => State(EDIT, "Corrected", GREEN, SEA),
        Mark::Pending => State(EYE, "To review", BLUE, ICE),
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
    let text_width = (ui.available_width() - 425.).max(180.);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.;
        ui.set_max_width(text_width);
        ui.label(title(title_text, 28.));
        ui.add(Label::new(muted(subtitle)).truncate())
            .on_hover_text(subtitle);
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
            .map(|s| {
                let updates = self.changes.as_ref().map_or(0, |c| c.count());
                let mut label = format!(
                    "{}  ·  {}",
                    s.domain(),
                    quantity(self.photos.len(), "photo")
                );
                if updates > 0 {
                    label.push_str(&format!("  ·  {updates} new or changed"));
                }
                label
            })
            .unwrap_or_else(|| {
                if self.photos.is_empty() {
                    "Local files and Shopify listings".into()
                } else {
                    format!("Local files  ·  {}", quantity(self.photos.len(), "photo"))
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
                    if !self.photos.is_empty() || self.coverage.is_some() {
                        if self.store.is_none()
                            && tool(
                                ui,
                                SYNC,
                                "Recheck local files and clear selections for changed images",
                            )
                            .clicked()
                        {
                            self.rescan();
                        }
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
        if self.store.is_some() && self.last_sync.is_none() && !self.busy() {
            ui.colored_label(
                WARN,
                "Partial catalog. Choose Sync now to check the remaining Shopify photos.",
            );
        }
        ui.add_space(6.);
        let prior = (self.filter, self.gallery_scope, self.search.clone());
        let mut counts = [0; 3];
        for p in &self.photos {
            if !self.gallery_scope.includes(p) {
                continue;
            }
            counts[match p.audit.status {
                Status::NeedsWork => 0,
                Status::Meets => 1,
                Status::Review => 2,
            }] += 1;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            for (f, label, n) in [
                (Filter::All, "All", counts.iter().sum::<usize>()),
                (Filter::Needs, "Needs processing", counts[0]),
                (Filter::Meets, "Meets standard", counts[1]),
                (Filter::Manual, "Check manually", counts[2]),
            ] {
                if chip(ui, &format!("{label}  {n}"), self.filter == f).clicked() {
                    self.filter = f;
                }
            }
            // In a wrapping row available_width() is the width of the *next*
            // line. Reserve space for the entire group, including Clear.
            if ui.available_size_before_wrap().x < if self.store.is_some() { 402. } else { 240. } {
                ui.end_row();
            }
            search(ui, &mut self.search);
            if self.store.is_some() {
                ComboBox::from_id_salt("shopify-gallery")
                    .height(328.)
                    .width(154.)
                    .selected_text(self.gallery_scope.label())
                    .show_ui(ui, |ui| {
                        for scope in [
                            GalleryScope::All,
                            GalleryScope::First,
                            GalleryScope::Additional,
                            GalleryScope::Shared,
                            GalleryScope::Exclusive,
                            GalleryScope::Changed,
                            GalleryScope::Unavailable,
                        ] {
                            ui.selectable_value(&mut self.gallery_scope, scope, scope.label());
                        }
                    });
            }
        });
        if prior.0 != self.filter || prior.1 != self.gallery_scope || prior.2 != self.search {
            self.catalog_anchor = None;
        }
        let term = self.search.trim().to_lowercase();
        let visible: Vec<_> = self
            .photos
            .iter()
            .enumerate()
            .filter(|(_, p)| p.visible(self.filter, self.gallery_scope, &term))
            .map(|(i, _)| i)
            .collect();
        let selected = self.selected();
        let compact_bar = ui.available_width() < 800.;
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
                    .on_hover_text("Click a photo, then Shift-click another to select a range of visible photos.")
                    .changed()
                {
                    self.catalog_anchor = None;
                    for &i in &visible {
                        self.photos[i].selected = all && self.photos[i].eligible();
                    }
                }
                if flat(
                    ui,
                    WAND,
                    if compact_bar {
                        "Select issues"
                    } else {
                        "Select needs processing"
                    },
                )
                .clicked()
                {
                    self.catalog_anchor = None;
                    for row in &mut self.photos {
                        row.selected = false;
                    }
                    for &n in &visible {
                        let p = &mut self.photos[n];
                        p.selected = p.eligible() && p.audit.status == Status::NeedsWork;
                    }
                }
                if selected > 0 && flat(ui, X, "Clear").clicked() {
                    self.catalog_anchor = None;
                    for p in &mut self.photos {
                        p.selected = false;
                    }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.busy() && selected > 0, |ui| {
                    let label = if compact_bar {
                        "Process"
                    } else {
                        "Process selected"
                    };
                    if primary(ui, PLAY, &format!("{label}  ({selected})")).clicked() {
                        self.modal(Dialog::Run);
                    }
                });
            });
        });
        ui.add_space(2.);
        if visible.is_empty() {
            let all = self.search.trim().is_empty() && self.filter == Filter::All;
            match self.gallery_scope {
                GalleryScope::Unavailable if all && self.last_sync.is_some() && !self.busy() => {
                    empty(
                        ui,
                        "All photos were available",
                        "The last sync could read every listing photo.",
                    )
                }
                GalleryScope::Changed
                    if all
                        && self
                            .changes
                            .as_ref()
                            .is_some_and(|c| c.has_baseline && c.unavailable == 0)
                        && !self.busy() =>
                {
                    empty(
                        ui,
                        "No new or changed photos",
                        "Manage store shows removed photos and the last completed sync.",
                    )
                }
                _ => empty(
                    ui,
                    "No images match this filter",
                    "Try a different search or status.",
                ),
            }
            return;
        }
        let mut action = None;
        grid(
            ui,
            ("catalog", self.filter),
            false,
            &visible,
            |ui, n, rect| {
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
                let mut hint = if photo.audit.reasons.is_empty() {
                    "Matches the measurable image standards".into()
                } else {
                    photo.audit.reasons.join("\n")
                };
                if let Some(listing) = &photo.listing {
                    hint = format!(
                        "{}\nGallery position {} · Used by {} product(s)\n{}",
                        listing.title, listing.position, listing.uses, hint
                    );
                }
                if let Some(change) = photo.change {
                    hint = format!("{}\n{hint}", change.label());
                }
                let cell = Cell {
                    title: photo.title(),
                    subtitle: photo
                        .change
                        .map_or(caption, |change| change.label().to_owned()),
                    photo: path,
                    source: None,
                    digest: photo
                        .input
                        .as_ref()
                        .and_then(|i| i.source_sha256.as_deref()),
                    status: audit_status(photo),
                    selected: photo.selected,
                    hint,
                    review: false,
                    selectable: photo.eligible(),
                };
                if let Some(a) = cell.show(ui, n, rect, &mut self.thumbs) {
                    action = Some((n, a));
                }
            },
        );
        if let Some((n, a)) = action
            && !self.busy()
        {
            if a == Click::Select && self.photos[n].eligible() {
                let add = !self.photos[n].selected;
                let anchor = if ui.input(|i| i.modifiers.shift) {
                    self.catalog_anchor
                } else {
                    None
                };
                for &index in selection_range(&visible, anchor, n) {
                    let photo = &mut self.photos[index];
                    photo.selected = add && photo.eligible();
                }
                self.catalog_anchor = Some(n);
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
                        let model = compact(&self.model_label, if w < 800. { 20 } else { 28 });
                        if flat(ui, AI, &model)
                            .on_hover_text(&self.model_label)
                            .clicked()
                        {
                            self.modal(Dialog::Model);
                        }
                    });
                    if w > 680. {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let bg = super::background::label(&self.prefs.preset);
                            if ui
                                .add_enabled_ui(!self.busy(), |ui| flat(ui, CHECKER, &bg))
                                .inner
                                .on_hover_text("Change the default export background")
                                .clicked()
                            {
                                self.modal(Dialog::Standards);
                            }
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
                    } else if self.store.is_some() && self.last_sync.is_none() {
                        ui.label(title("Catalog sync incomplete", 25.));
                        ui.label(muted(
                            "Choose Manage store for details, or Sync now to try again.",
                        ));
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
        let mut ids: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (match self.filter {
                    Filter::Pending => r.mark == Mark::Pending && r.item.error.is_none(),
                    Filter::Approved => r.mark == Mark::Approved,
                    Filter::Flagged => r.mark == Mark::Flagged,
                    Filter::Warnings => r.warning(),
                    Filter::Mask => r.mask_warning(),
                    Filter::Inferred => r.inferred(),
                    Filter::Enlarged => r.geometry().is_some_and(|g| g.scale > 1.),
                    Filter::Shared => r.item.input.listing_count() > 1,
                    Filter::Edited => r.edited(),
                    Filter::Failed => r.item.error.is_some(),
                    _ => true,
                }) && r.item.input.matches(&query)
            })
            .map(|(i, _)| i)
            .collect();
        self.review_order.sort(&self.rows, &mut ids);
        ids
    }
    pub(super) fn mark(&mut self, n: usize, mark: Mark) -> bool {
        if !self.can_review() {
            return false;
        }
        let Some(dir) = &self.folder else {
            return false;
        };
        let row = &mut self.rows[n];
        let updated = if row.mark == mark {
            Mark::Pending
        } else {
            mark
        };
        if let Err(e) = row.decide(dir, updated, row.edit.clone()) {
            self.error = Some(format!("{e:#}"));
            false
        } else {
            self.review_selection.rows.remove(&n);
            self.message = format!("{}   ·   {:?}", row.item.input.label, updated);
            true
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
        let masks = self.rows.iter().filter(|r| r.mask_warning()).count();
        let inferred = self.rows.iter().filter(|r| r.inferred()).count();
        let enlarged = self
            .rows
            .iter()
            .filter(|r| r.geometry().is_some_and(|g| g.scale > 1.))
            .count();
        let shared = self
            .rows
            .iter()
            .filter(|r| r.item.input.listing_count() > 1)
            .count();
        let edited = self.rows.iter().filter(|r| r.edited()).count();
        let pending = self.rows.len() - approved - failed - flagged;
        let running = self.task.as_ref().is_some_and(|t| t.kind == Kind::Batch);
        let summary = if running {
            "Processing locally…".into()
        } else if !self.rows.is_empty() {
            format!(
                "{}  ·  {approved} approved  ·  {flagged} flagged",
                quantity(self.rows.len(), "result")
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
                        {
                            self.check_export();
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
        let ids = self.review_indices();
        if let Some(manifest) = &self.manifest {
            let stopped = self.rows.len() < manifest.inputs.len() || failed > 0;
            let model = compact(&manifest.model.name, 24);
            let layout = format!(
                "{}  ·  {}",
                layout_text(&manifest.preset),
                super::background::label(&manifest.preset)
            );
            ui.horizontal_wrapped(|ui| {
                badge(ui, AI, &model, GREEN, SEA);
                ui.label(muted(layout));
                if stopped && !self.busy() && button(ui, PLAY, "Resume / retry").clicked() {
                    self.modal(Dialog::Resume);
                }
                if !self.busy()
                    && ids.iter().any(|&i| self.rows[i].item.error.is_none())
                    && flat(ui, STACK, "Reuse cutouts")
                        .on_hover_text("Make a new batch from the visible full-resolution cutouts")
                        .clicked()
                {
                    self.modal(Dialog::Reuse);
                }
                if !self.busy() && !ids.is_empty() && flat(ui, SYNC, "Run again")
                    .on_hover_text("Create a new batch from matching inputs using the current model and standards")
                    .clicked()
                {
                    self.modal(Dialog::Reprocess);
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
        let previous = (self.filter, self.search.clone(), self.review_order);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            for (f, label, n) in [
                (Filter::All, "All", self.rows.len()),
                (Filter::Pending, "To review", pending),
                (Filter::Warnings, "Warnings", warnings),
                (Filter::Mask, "Check mask", masks),
                (Filter::Inferred, "New masks", inferred),
                (Filter::Enlarged, "Enlarged", enlarged),
                (Filter::Shared, "Shared", shared),
                (Filter::Edited, "Edited", edited),
                (Filter::Flagged, "Flagged", flagged),
                (Filter::Approved, "Approved", approved),
                (Filter::Failed, "Failed", failed),
            ] {
                if matches!(f, Filter::Mask | Filter::Inferred | Filter::Enlarged | Filter::Shared | Filter::Edited | Filter::Failed)
                    && n == 0 && self.filter != f {
                    continue;
                }
                let response = chip(ui, &format!("{label}  {n}"), self.filter == f);
                if response.clicked() {
                    self.filter = f;
                }
                if f == Filter::Inferred {
                    response.on_hover_text("Photos cut out by a model or local adapter in this batch. Check these even if there was no warning.");
                } else if f == Filter::Enlarged {
                    response.on_hover_text("Every result enlarged beyond its native trimmed size, including small increases below the warning threshold.");
                } else if f == Filter::Shared {
                    response.on_hover_text("One processed photo used by multiple selected listings. Open it to see the products.");
                }
            }
            if ui.available_size_before_wrap().x < 565. {
                ui.end_row();
            }
            search(ui, &mut self.search);
            ComboBox::from_id_salt("review-order")
                .width(165.)
                .selected_text(self.review_order.label())
                .show_ui(ui, |ui| {
                    for order in OrderBy::ALL {
                        let choice = ui.selectable_value(&mut self.review_order, order, order.label());
                        if order == OrderBy::Attention {
                            choice.on_hover_text("Failures and interrupted reviews, mask warnings, new masks, then other warnings.");
                        } else if order == OrderBy::Smallest {
                            choice.on_hover_text("By the longest side of each native cutout before resizing.");
                        }
                    }
                });
            ui.checkbox(&mut self.compare_pairs, "Compare originals")
                .on_hover_text("Show each original beside its result while scrolling.");
        });
        ui.add_space(4.);
        let ids = if previous.0 == self.filter
            && previous.1 == self.search
            && previous.2 == self.review_order
        {
            ids
        } else {
            self.review_selection = Default::default();
            self.review_indices()
        };
        let pending =
            |row: &Entry| row.mark == Mark::Pending && !row.interrupted && row.item.error.is_none();
        let eligible: Vec<_> = ids
            .iter()
            .copied()
            .filter(|&n| pending(&self.rows[n]))
            .collect();
        // The visible order can differ from batch order. A mask edit or
        // recovered decision can also take a photo out of the active filter.
        if !self.review_selection.rows.is_empty() {
            let mut allowed = vec![false; self.rows.len()];
            for &i in &eligible {
                allowed[i] = true;
            }
            self.review_selection
                .rows
                .retain(|&i| allowed.get(i) == Some(&true));
        }
        if !self.review_selection.rows.is_empty() {
            let count = self.review_selection.rows.len();
            ui.add_enabled_ui(!self.busy(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(title(format!("{count} selected"), 15.));
                    if count < eligible.len() && flat(ui, CHECK, &format!("Select all pending ({})",eligible.len()))
                        .on_hover_text("All pending results matching this filter, including those below the fold. Interrupted reviews are excluded.")
                        .clicked() {
                        self.review_selection.rows = eligible.iter().copied().collect();
                    }
                    if flat(ui, X, "Clear").clicked() {
                        self.review_selection = Default::default();
                    }
                    if button(ui, FLAG, "Flag selected").clicked() {
                        self.modal(Dialog::Group(Mark::Flagged));
                    }
                    if primary(ui, CHECK, "Approve selected").clicked() {
                        self.modal(Dialog::Group(Mark::Approved));
                    }
                });
            });
            ui.add_space(3.);
        }
        if ids.is_empty() {
            empty(ui, "No matching results", "Try another filter.");
            return;
        }
        let Some(folder) = &self.folder else { return };
        let mut action = None;
        let can_review = self.can_review();
        let paired = self.compare_pairs;
        grid(
            ui,
            ("review", self.filter, self.review_order),
            paired,
            &ids,
            |ui, n, rect| {
                let row = &self.rows[n];
                let path = row.export(folder);
                let subtitle = row
                    .geometry()
                    .map(|g| format!("{} × {}  ·  {:.2}×", g.trimmed[0], g.trimmed[1], g.scale))
                    .unwrap_or_else(|| "View error".into());
                let mut hint = row.item.error.clone().unwrap_or_else(|| {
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
                if row.interrupted {
                    hint = format!(
                        "An interrupted review was recovered. Check this photo again.\n{hint}"
                    );
                }
                if let Some(source) = row.item.mask_source {
                    hint = format!("{}\n{hint}", source.label());
                }
                let links = row.item.input.listing_count();
                if links > 1 {
                    hint = format!("Shared by {links} selected listings\n{hint}");
                }
                if row.edit.is_some() {
                    hint = format!("Edited mask\n{hint}");
                }
                let cell = Cell {
                    title: row.item.input.label.clone(),
                    subtitle,
                    photo: path.as_deref(),
                    source: paired.then(|| {
                        (
                            row.item.input.path.as_path(),
                            row.source_hash(self.manifest.as_ref()),
                        )
                    }),
                    digest: row.export_hash(),
                    status: review_status(row),
                    selected: self.review_selection.rows.contains(&n),
                    hint,
                    review: true,
                    selectable: pending(row) && can_review,
                };
                if let Some(a) = cell.show(ui, n, rect, &mut self.thumbs) {
                    action = Some((n, a));
                }
            },
        );
        if let Some((n, a)) = action
            && self.can_review()
        {
            match a {
                Click::Select => {
                    self.review_selection
                        .toggle(n, ui.input(|i| i.modifiers.shift), &eligible);
                }
                Click::Flag => {
                    self.mark(n, Mark::Flagged);
                }
                Click::Approve => {
                    self.mark(n, Mark::Approved);
                }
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
                let info = self.prefs.batches.get(path).cloned().unwrap_or_default();
                let label = if info.label.is_empty() {
                    history_title(path)
                } else {
                    info.label
                };
                card().show(ui, |ui| {
                    ui.set_min_width(width);
                    ui.horizontal(|ui| {
                        ui.label(glyph(LOCAL, 29., GREEN));
                        ui.allocate_ui_with_layout(
                            vec2((width - 313.).max(135.), 63.),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.add(Label::new(title(&label, 16.)).truncate())
                                    .on_hover_text(&label);
                                if !info.description.is_empty() {
                                    ui.add(Label::new(muted(&info.description)).truncate())
                                        .on_hover_text(&info.description);
                                }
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
                                if tool(ui, EDIT, "Name this batch").clicked() {
                                    self.modal(Dialog::Label(path.clone()));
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
            let path = self.prefs.recent.remove(i);
            self.prefs.batches.remove(&path);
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
    id: impl std::hash::Hash,
    paired: bool,
    visible: &[usize],
    mut draw: impl FnMut(&mut Ui, usize, Rect),
) {
    let gap = 13.;
    let width = ui.available_width() - 12.;
    let min_width = if paired { 401. } else { 220. };
    let cols = ((width + gap) / min_width).floor().max(1.) as usize;
    let w = (width - gap * (cols as f32 - 1.)) / cols as f32;
    // On shorter displays keep a complete card, including its decision
    // buttons, in view. Preserve enough space for the image and badges.
    let h = ((w * if paired { 0.44 } else { 0.85 }).min(268.) + 77.)
        .min((ui.available_height() - 2.).max(178.));
    ui.spacing_mut().item_spacing.y = gap;
    ScrollArea::vertical()
        .id_salt((id, paired))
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
    digest: Option<&'a str>,
    source: Option<(&'a Path, Option<&'a str>)>,
    status: State,
    selected: bool,
    hint: String,
    review: bool,
    selectable: bool,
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
        let mut zone = Rect::from_min_max(r.min + vec2(7., 7.), r.max - vec2(7., 65.));
        if let Some((path, hash)) = self.source {
            let mut original = zone;
            original.max.x = zone.center().x - 3.;
            zone.min.x = zone.center().x + 3.;
            p.rect_filled(original, 9, SURFACE);
            p.text(
                pos2(original.left() + 39., original.top() + 18.),
                Align2::LEFT_CENTER,
                "Original",
                display(13.),
                MUTED,
            );
            if let Some(tex) = thumbs.get(path, false, hash) {
                let mut area = original.shrink(5.);
                area.min.y += 29.;
                paint_texture(p, &tex, fit(area, tex.size_vec2()));
            } else if thumbs.failed(path, false, hash) {
                p.text(
                    original.center(),
                    Align2::CENTER_CENTER,
                    "Original unavailable",
                    FontId::proportional(13.),
                    RED,
                );
            } else {
                p.text(
                    original.center(),
                    Align2::CENTER_CENTER,
                    PHOTO,
                    symbols(29.),
                    MUTED,
                );
            }
        }
        p.rect_filled(zone, 9, Color32::from_rgb(240, 243, 242));
        if self.source.is_some() {
            p.text(
                pos2(zone.left() + 10., zone.top() + 18.),
                Align2::LEFT_CENTER,
                "Result",
                display(13.),
                GREEN,
            );
        }
        let preview = self
            .photo
            .and_then(|path| thumbs.get(path, false, self.digest));
        if let Some(tex) = &preview {
            let mut product = zone.shrink(4.);
            product.min.y += if self.source.is_some() { 30. } else { 24. };
            paint_texture(p, tex, fit(product, tex.size_vec2()));
        } else {
            let failed = self
                .photo
                .is_none_or(|file| thumbs.failed(file, false, self.digest));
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
        let mut pressed = None;
        if self.selectable && (!self.review || preview.is_some()) {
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
            if self.review
                && ui
                    .interact(b.expand(4.), id.with("choose"), Sense::click())
                    .on_hover_text("Select for group review · Shift-click to select a range")
                    .clicked()
            {
                pressed = Some(Click::Select);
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
        let controls = if self.review && (preview.is_some() || icon == GOOD) {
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
