use super::{
    App, Dialog,
    gallery::{State, review_status},
    widgets::*,
};
use crate::{
    brush::{Brush, Editor, MAX_POINTS, Region, Tool},
    review::Mark,
};
use eframe::egui::{Frame, *};

/// Ignore held keys and platform shortcuts (in particular Ctrl/Cmd+A).
fn review_key(events: &[Event]) -> Option<(Mark, bool)> {
    events.iter().find_map(|event| {
        if let Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } = event
            && (modifiers.is_none() || *modifiers == Modifiers::SHIFT)
        {
            let mark = match key {
                Key::A => Mark::Approved,
                Key::F => Mark::Flagged,
                _ => return None,
            };
            Some((mark, modifiers.shift))
        } else {
            None
        }
    })
}

pub(super) struct Retouch {
    pub editor: Editor,
    brush: Brush,
    texture: TextureHandle,
    dragging: bool,
    mode: EditMode,
    points: Vec<[f32; 2]>,
    view: MaskView,
    note: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditMode {
    Brush,
    Piece,
    Outline,
    Move,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum MaskView {
    #[default]
    Cutout,
    Overlay,
    Alpha,
}

impl MaskView {
    fn next(self) -> Self {
        match self {
            Self::Cutout => Self::Overlay,
            Self::Overlay => Self::Alpha,
            Self::Alpha => Self::Cutout,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Cutout => "Cutout",
            Self::Overlay => "Overlay",
            Self::Alpha => "Mask",
        }
    }
    fn pixel(self, mut color: [u8; 4], alpha: u8) -> [u8; 4] {
        match self {
            Self::Cutout => {
                color[3] = alpha;
                color
            }
            Self::Overlay => {
                // Keep the original detail visible beneath the removal tint.
                let tint = (255 - u32::from(alpha)) * 3 / 5;
                for (c, target) in color[..3].iter_mut().zip([235u32, 52, 88]) {
                    *c = ((u32::from(*c) * (255 - tint) + target * tint + 127) / 255) as u8;
                }
                color
            }
            Self::Alpha => [alpha, alpha, alpha, 255],
        }
    }
}
impl Retouch {
    pub(super) fn unsaved(&self) -> bool {
        self.editor.has_changes() || !self.points.is_empty()
    }
    fn can_save(&self) -> bool {
        self.editor.has_changes() && self.points.is_empty()
    }
    pub fn new(editor: Editor, ctx: &Context) -> Self {
        let view = MaskView::default();
        let texture = ctx.load_texture("paint", preview(&editor, view), TextureOptions::LINEAR);
        let radius = (editor.original().width().max(editor.original().height()) as f32 * 0.024)
            .clamp(2., 90.);
        Self {
            editor,
            texture,
            brush: Brush {
                radius,
                ..Brush::default()
            },
            dragging: false,
            mode: EditMode::Brush,
            points: Vec::new(),
            view,
            note: None,
        }
    }
    fn update(&mut self) {
        self.texture
            .set(preview(&self.editor, self.view), TextureOptions::LINEAR);
    }
    fn tool_mode(&mut self, mode: EditMode) {
        self.editor.finish();
        self.dragging = false;
        self.mode = mode;
        self.note = None;
    }
    fn clear_outline(&mut self) -> bool {
        if self.points.is_empty() {
            return false;
        }
        self.points.clear();
        self.note = None;
        true
    }
    fn apply_outline(&mut self, action: Region) {
        match self.editor.polygon(&self.points, action) {
            Ok(0) => self.note = Some("No pixels changed. Adjust the outline or clear it.".into()),
            Ok(_) => {
                self.clear_outline();
                self.note = Some("Outline applied.".into());
                self.update();
            }
            Err(e) => self.note = Some(e.to_string()),
        }
    }
    fn outline_controls(&mut self, ui: &mut Ui, undo: bool) {
        ui.horizontal_wrapped(|ui| {
            let n = self.points.len();
            ui.label(title(format!("Outline  ·  {n} / {MAX_POINTS}"), 14.));
            if tool(ui, UNDO, "Remove last point (Backspace)").clicked() || undo {
                self.points.pop();
                self.note = None;
                return;
            }
            if flat(ui, X, "Clear")
                .on_hover_text("Clear the outline (Esc)")
                .clicked()
            {
                self.clear_outline();
                return;
            }
            ui.separator();
            for (region, icon, label, detail) in [
                (
                    Region::Erase,
                    ERASE,
                    "Erase inside",
                    "Remove the outlined area.",
                ),
                (
                    Region::Restore,
                    RESTORE,
                    "Restore inside",
                    "Recover original pixels in the outline.",
                ),
                (
                    Region::Keep,
                    CHECK,
                    "Keep inside",
                    "Remove everything outside the outline. Keep existing transparency inside.",
                ),
            ] {
                if ui
                    .add_enabled_ui(n >= 3, |ui| button(ui, icon, label))
                    .inner
                    .on_hover_text(detail)
                    .on_disabled_hover_text("Click at least three points on the photo.")
                    .clicked()
                {
                    self.apply_outline(region);
                    break;
                }
            }
        });
        if let Some(message) = &self.note {
            ui.colored_label(WARN, message);
        }
    }
    fn toolbar(&mut self, ui: &mut Ui, keys: bool) {
        let keys = keys && !ui.ctx().wants_keyboard_input();
        // egui ignores extra Shift when matching a command. Consume redo first.
        let redo = keys
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y)
            });
        let undo = keys && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z));
        let shortcut = |key| keys && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if shortcut(Key::M) {
            self.view = self.view.next();
            self.update();
        }
        if !self.points.is_empty() {
            let remove = undo || shortcut(Key::Backspace);
            self.outline_controls(ui, remove);
            return;
        }
        if shortcut(Key::OpenBracket) {
            self.brush.radius = (self.brush.radius / 1.25).max(0.5);
        }
        if shortcut(Key::CloseBracket) {
            self.brush.radius = (self.brush.radius * 1.25).min(512.);
        }
        let erase = shortcut(Key::E);
        let restore = shortcut(Key::R);
        let outline = shortcut(Key::P);
        ui.horizontal_wrapped(|ui| {
            for (tool, icon, text, pressed) in [
                (Tool::Erase, ERASE, "Erase", erase),
                (Tool::Restore, RESTORE, "Restore", restore),
            ] {
                let active = self.mode == EditMode::Brush && self.brush.tool == tool;
                if ui
                    .selectable_label(
                        active,
                        combined(icon, text, 14., if active { GREEN } else { INK }),
                    )
                    .clicked()
                    || pressed
                {
                    self.brush.tool = tool;
                    self.tool_mode(EditMode::Brush);
                }
            }
            if ui
                .selectable_label(self.mode == EditMode::Piece, "Remove piece")
                .on_hover_text(
                    "Click one disconnected area to erase it. Undo restores the whole piece.",
                )
                .clicked()
            {
                self.tool_mode(EditMode::Piece);
            }
            if ui
                .selectable_label(self.mode == EditMode::Outline, "Outline")
                .on_hover_text("Click around a box, prop or missing area. Erase, restore or keep the inside (P).")
                .clicked() || outline
            {
                self.tool_mode(EditMode::Outline);
            }
            if ui
                .selectable_label(self.mode == EditMode::Move, combined(PAN, "Move", 14., INK))
                .clicked()
            {
                self.tool_mode(EditMode::Move);
            }
            ui.separator();
            if self.mode == EditMode::Brush {
                ui.label(muted("Radius"));
                ui.spacing_mut().slider_width = 82.;
                ui.add(
                    Slider::new(&mut self.brush.radius, 0.5..=512.)
                        .logarithmic(true)
                        .suffix(" px")
                        .max_decimals(1),
                )
                .on_hover_text("Use [ or ] to resize the brush");
                ui.label(muted("Softness"));
                ui.add(Slider::new(&mut self.brush.softness, 0.0..=1.0).max_decimals(2));
            }
            if ui
                .add_enabled_ui(self.editor.can_undo(), |ui| tool(ui, UNDO, "Undo mask edit"))
                .inner
                .clicked()
                || undo
            {
                self.editor.undo();
                self.note = None;
                self.update();
            }
            if ui
                .add_enabled_ui(self.editor.can_redo(), |ui| tool(ui, REDO, "Redo mask edit"))
                .inner
                .clicked()
                || redo
            {
                self.editor.redo();
                self.note = None;
                self.update();
            }
            if self.mode == EditMode::Piece {
                ui.label(muted(
                    self.note
                        .as_deref()
                        .unwrap_or("Click a disconnected area to remove it."),
                ));
            } else if self.mode == EditMode::Outline {
                ui.label(muted(self.note.as_deref().unwrap_or("Click 3+ corners.")));
            }
        });
    }
    fn outline(&mut self, ui: &mut Ui, res: &Response, rect: Rect, clip: Rect, allow: bool) {
        let (w, h) = self.editor.original().dimensions();
        let size = vec2(w as f32, h as f32);
        let cursor = res
            .hover_pos()
            .filter(|&p| allow && clip.contains(p) && rect.expand(5.).contains(p))
            .map(|p| rect.clamp(p));
        if let Some(p) = cursor {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if res.clicked() {
                // Store native coordinates so a zoom or pan never moves a vertex.
                let q = ((p - rect.min) / rect.size() * size).clamp(Vec2::ZERO, size);
                let point = [q.x, q.y];
                if self.points.len() == MAX_POINTS {
                    self.note =
                        Some("Point limit reached. Apply the outline or remove a point.".into());
                } else if self.points.last() != Some(&point) {
                    self.points.push(point);
                    self.note = None;
                }
            }
        }
        let draw = ui.painter().with_clip_rect(clip);
        let positions: Vec<_> = self
            .points
            .iter()
            .map(|&[x, y]| rect.min + vec2(x, y) / size * rect.size())
            .collect();
        let line = |a, b, tint| {
            draw.line_segment([a, b], stroke(3., PINE));
            draw.line_segment([a, b], stroke(1.5, tint));
        };
        if let Some(&last) = positions.last() {
            if positions.len() >= 3 {
                line(last, positions[0], WHITE);
            }
            if let Some(p) = cursor {
                draw.line_segment([last, p], stroke(1.5, GREEN));
            }
        }
        for pair in positions.windows(2) {
            line(pair[0], pair[1], MINT);
        }
        for p in positions {
            draw.circle(p, 4., WHITE, stroke(1.8, GREEN));
        }
    }
    fn stroke(&mut self, ui: &mut Ui, res: &Response, rect: Rect, clip: Rect, allow: bool) {
        if self.mode == EditMode::Outline {
            self.outline(ui, res, rect, clip, allow);
            return;
        }
        let pos = res.hover_pos().or_else(|| res.interact_pointer_pos());
        let paint = res.is_pointer_button_down_on() || res.clicked();
        if allow
            && let Some(xy) = pos
            && rect.contains(xy)
            && clip.contains(xy)
        {
            let scale = rect.width() / self.editor.original().width() as f32;
            if self.mode == EditMode::Piece {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                if res.clicked() {
                    let point = (xy - rect.min) / scale;
                    self.note = Some(
                        match self.editor.erase_piece(point.x as u32, point.y as u32) {
                            Ok(0) => "This point is already transparent.".into(),
                            Ok(_) => {
                                self.update();
                                "Piece removed. Undo to restore it.".into()
                            }
                            Err(err) => err.to_string(),
                        },
                    );
                }
                return;
            }
            let radius = self.brush.radius * scale;
            let cursor = ui.painter().with_clip_rect(clip);
            cursor.circle_stroke(xy, radius + 1., stroke(1.5, Color32::BLACK));
            cursor.circle_stroke(xy, radius, stroke(1.5, WHITE));
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if paint {
                let point = (xy - rect.min) / scale;
                self.editor.paint([point.x, point.y], &self.brush);
                self.dragging = true;
                self.update();
                ui.ctx().request_repaint();
                return;
            }
        }
        if self.dragging {
            self.editor.finish();
            self.dragging = false;
        }
    }
}

// Keep the working mask at input resolution. A bounded texture keeps brush strokes
// responsive even when the original is too large for an integrated GPU texture.
fn preview(e: &Editor, view: MaskView) -> ColorImage {
    let im = e.original();
    let (w, h) = im.dimensions();
    let scale = (1800. / w.max(h) as f64).min(1.);
    let [a, b] = [w, h].map(|v| ((v as f64 * scale).round() as u32).max(1));
    let mut data = Vec::with_capacity((a * b * 4) as usize);
    for y in 0..b {
        for x in 0..a {
            let i = ((x * 2 + 1) * w / (2 * a)).min(w - 1);
            let j = ((y * 2 + 1) * h / (2 * b)).min(h - 1);
            let pixel = view.pixel(im.get_pixel(i, j).0, e.mask().get_pixel(i, j)[0]);
            data.extend_from_slice(&pixel);
        }
    }
    ColorImage::from_rgba_unmultiplied([a as usize, b as usize], &data)
}

impl App {
    fn exit_paint(&mut self) {
        if self.retouch.as_ref().is_some_and(Retouch::unsaved) {
            self.modal(Dialog::Discard);
        } else {
            self.retouch = None;
            self.zoom = 1.;
            self.pan = Vec2::ZERO;
        }
    }
    fn reset_zoom(&mut self) {
        self.zoom = 1.;
        self.pan = Vec2::ZERO;
    }
    fn navigate(&mut self, n: usize, step: isize) {
        let visible = self.review_indices();
        let dest = if step < 0 {
            visible.into_iter().rev().find(|&i| i < n)
        } else {
            visible.into_iter().find(|&i| i > n)
        };
        if let Some(i) = dest {
            self.detail = Some(i);
            self.reset_zoom();
        }
    }
    fn review_and_advance(&mut self, n: usize, mark: Mark, advance: bool) {
        // Shift applies a decision even when it already matches, without toggling it off.
        if !(advance && self.rows[n].mark == mark) && !self.mark(n, mark) {
            return;
        }
        if advance {
            let visible = self.review_indices();
            let pending = |&i: &usize| {
                i != n && self.rows[i].item.error.is_none() && self.rows[i].mark == Mark::Pending
            };
            self.detail = visible
                .iter()
                .copied()
                .filter(pending)
                .find(|i| *i > n)
                .or_else(|| visible.into_iter().find(pending));
            self.reset_zoom();
        }
    }
    pub(super) fn compare(&mut self, ctx: &Context, n: usize) {
        if n >= self.rows.len() {
            self.detail = None;
            self.retouch = None;
            return;
        }
        let edit = self.retouch.is_some();
        let interactive = self.can_review() && self.dialog.is_none() && self.error.is_none();
        let key = |code| interactive && ctx.input(|i| i.key_pressed(code));
        if key(Key::Escape) {
            if let Some(editor) = self.retouch.as_mut() {
                if !editor.clear_outline() {
                    self.exit_paint();
                }
            } else {
                self.detail = None;
                return;
            }
        }
        let state = review_status(&self.rows[n]);
        let failed = self.rows[n].item.error.is_some();
        let export_path = self
            .folder
            .as_deref()
            .and_then(|folder| self.rows[n].export(folder));
        let export_hash = self.rows[n].export_hash();
        let export_tex = if edit {
            None
        } else {
            export_path
                .as_deref()
                .and_then(|path| self.thumbs.get(path, true, export_hash))
        };
        let missing = export_path
            .as_deref()
            .is_some_and(|path| self.thumbs.failed(path, true, export_hash));
        let decision = if interactive && !edit && !failed {
            ctx.input(|i| review_key(&i.events))
        } else {
            None
        };
        let visible = self.review_indices();
        let prev = visible.iter().any(|i| *i < n);
        let next = visible.iter().any(|i| *i > n);
        let index = visible
            .iter()
            .position(|i| *i == n)
            .map(|i| format!("{} / {}", i + 1, visible.len()))
            .unwrap_or_else(|| "Reviewed".into());
        TopBottomPanel::top("detail_header")
            .frame(
                Frame::new()
                    .fill(WHITE)
                    .inner_margin(Margin::symmetric(20, 12)),
            )
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.can_review(), |ui| {
                    ui.horizontal(|ui| {
                        if edit {
                            if button(ui, BACK, "Cancel edit").clicked() {
                                self.exit_paint();
                            }
                        } else if button(ui, BACK, "Review").clicked() {
                            self.detail = None;
                        }
                        let label = &self.rows[n].item.input.label;
                        let name_width = (ui.available_width() - 362.).max(100.);
                        ui.add_sized(
                            vec2(name_width.min(490.), 26.),
                            Label::new(title(label, 17.)).truncate().halign(Align::Min),
                        )
                        .on_hover_text(label);
                        let State(icon, name, fg, bg) = state;
                        badge(ui, icon, name, fg, bg);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if edit {
                                let can_save = self.retouch.as_ref().is_some_and(Retouch::can_save);
                                if ui
                                    .add_enabled_ui(can_save, |ui| {
                                        primary(ui, SAVE, "Save revision")
                                    })
                                    .inner
                                    .on_disabled_hover_text(
                                        "Apply your changes and finish any open outline first.",
                                    )
                                    .clicked()
                                {
                                    self.save_mask(n);
                                }
                            } else {
                                if ui
                                    .add_enabled_ui(next, |ui| tool(ui, NEXT, "Next (→)"))
                                    .inner
                                    .clicked()
                                    || key(Key::ArrowRight)
                                {
                                    self.navigate(n, 1);
                                }
                                ui.label(title(index, 14.));
                                if ui
                                    .add_enabled_ui(prev, |ui| tool(ui, PREV, "Previous (←)"))
                                    .inner
                                    .clicked()
                                    || key(Key::ArrowLeft)
                                {
                                    self.navigate(n, -1);
                                }
                            }
                        });
                    });
                });
            });
        TopBottomPanel::bottom("detail_footer")
            .frame(
                Frame::new()
                    .fill(WHITE)
                    .inner_margin(Margin::symmetric(20, 12)),
            )
            .show(ctx, |ui| {
                if let Some(err) = &self.rows[n].item.error {
                    ScrollArea::vertical().max_height(105.).show(ui, |ui| {
                        inline_error(ui, err);
                    });
                } else if let Some(e) = &mut self.retouch {
                    ui.add_enabled_ui(interactive, |ui| e.toolbar(ui, interactive));
                } else {
                    if missing {
                        inline_error(ui, "Cannot display the saved result. Restore the file in the batch folder, then retry the preview.");
                    }
                    if self.rows[n].interrupted {
                        ui.colored_label(WARN, "The last decision was interrupted. Check this result again.");
                    }
                    if let Some(g) = self.rows[n].geometry()
                        && !g.warnings.is_empty()
                    {
                        ScrollArea::vertical()
                            .id_salt(("mask-notes", n))
                            .max_height(82.)
                            .show(ui, |ui| {
                                for text in &g.warnings {
                                    ui.label(RichText::new(text).color(WARN).size(14.));
                                }
                            });
                    }
                    ui.add_enabled_ui(interactive, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui.add_enabled_ui(!self.busy(), |ui| button(ui, RESTORE, "Edit mask"))
                                .inner.clicked() {
                                self.edit_mask(n);
                            }
                            if self.rows[n].edit.is_some()
                                && button(ui, UNDO, "Original mask").clicked()
                                && let Some(dir) = &self.folder
                                && let Err(e) = self.rows[n].decide(dir, Mark::Pending, None)
                            {
                                self.error = Some(e.to_string());
                            }
                            if let Some(g) = self.rows[n].geometry() {
                                ui.label(muted(format!(
                                    "{} × {}  →  {} × {}   ({:.2}×)",
                                    g.trimmed[0], g.trimmed[1], g.subject[0], g.subject[1], g.scale
                                )));
                            }
                            let count = self.rows[n].item.input.listing_count();
                            if count > 0 {
                                let label = if count == 1 { "Listing".to_owned() } else { format!("{count} listings") };
                                if button(ui, SHOP, &label).on_hover_text("View the products using this photo").clicked() {
                                    self.modal(Dialog::Listings(n));
                                }
                            }
                            let marked = self.rows[n].mark;
                            let flag = button(
                                ui,
                                FLAG,
                                if marked == Mark::Flagged {
                                    "Unflag  F"
                                } else {
                                    "Flag  F"
                                },
                            ).on_hover_text("Shift + F: flag and go to the next unreviewed result");
                            let can_approve = export_tex.is_some() || marked == Mark::Approved;
                            let approve = ui.add_enabled_ui(can_approve, |ui| primary(
                                ui,
                                CHECK,
                                if marked == Mark::Approved {
                                    "Unapprove  A"
                                } else {
                                    "Approve  A"
                                },
                            )).inner.on_hover_text("Shift + A: approve and go to the next unreviewed result");
                            if flag.clicked() {
                                self.mark(n, Mark::Flagged);
                            } else if approve.clicked() {
                                self.mark(n, Mark::Approved);
                            } else if let Some((mark, advance)) = decision
                                && (mark == Mark::Flagged || can_approve)
                            {
                                self.review_and_advance(n,mark,advance);
                            }
                        });
                    });
                }
            });
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(SURFACE)
                    .inner_margin(Margin::symmetric(20, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if !failed {
                        ui.checkbox(&mut self.show_original, "Show original");
                    }
                    if let Some(edit) = &mut self.retouch {
                        let old = edit.view;
                        ComboBox::from_id_salt("mask-view")
                            .width(104.)
                            .selected_text(old.label())
                            .show_ui(ui, |ui| {
                                for v in [MaskView::Cutout, MaskView::Overlay, MaskView::Alpha] {
                                    ui.selectable_value(&mut edit.view, v, v.label());
                                }
                            })
                            .response
                            .on_hover_text("M: cycle cutout, red overlay and grayscale mask");
                        if old != edit.view {
                            edit.update();
                        }
                    }
                    ui.separator();
                    for (k, label) in ["Grid", "White", "Dark"].into_iter().enumerate() {
                        if chip(ui, label, self.backdrop == k).clicked() {
                            self.backdrop = k;
                        }
                    }
                    ui.separator();
                    if tool(ui, MINUS, "Zoom out").clicked() {
                        self.zoom = (self.zoom / 1.35).max(1.);
                    }
                    ui.label(title(format!("{:.0}%", self.zoom * 100.), 14.));
                    if tool(ui, PLUS, "Zoom in").clicked() {
                        self.zoom = (self.zoom * 1.35).min(15.);
                    }
                    if tool(ui, ZOOM, "Fit").clicked() {
                        self.reset_zoom();
                    }
                    if ui.available_size_before_wrap().x > 195. {
                        ui.label(muted(if edit {
                            "Space + drag to move"
                        } else {
                            "Scroll to zoom · drag to move"
                        }));
                    }
                });
                let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
                let split = self.show_original && !failed;
                let w = if split {
                    (area.width() - 14.) * 0.5
                } else {
                    area.width()
                };
                if split || failed {
                    let item = &self.rows[n].item;
                    let hash = self
                        .manifest
                        .as_ref()
                        .and_then(|m| m.hashes.get(item.index))
                        .and_then(Option::as_deref)
                        .or(item.input.source_sha256.as_deref());
                    let tex = self.thumbs.get(&item.input.path, true, hash);
                    let mut r = area;
                    r.max.x = area.left() + w;
                    let failed_preview = self.thumbs.failed(&item.input.path, true, hash);
                    self.panel(
                        ui,
                        r,
                        if failed_preview {
                            "Original unavailable"
                        } else {
                            "Original"
                        },
                        tex.as_ref(),
                        false,
                        interactive,
                    );
                }
                if !failed {
                    let mut r = area;
                    r.min.x = r.right() - w;
                    let (tex, label) = if let Some(e) = &self.retouch {
                        let description = match e.view {
                            MaskView::Cutout => "Edit native cutout",
                            MaskView::Overlay => "Red shows removed areas",
                            MaskView::Alpha => "Mask  ·  White keeps, black removes",
                        };
                        (Some(e.texture.clone()), description.to_owned())
                    } else {
                        let label = if missing {
                            "Result unavailable".into()
                        } else if self.rows[n].edit.is_some() {
                            "Normalized  ·  Edited mask".into()
                        } else if let Some(source) = self.rows[n].item.mask_source {
                            format!("Normalized  ·  {}", source.label())
                        } else {
                            "Normalized".to_owned()
                        };
                        (export_tex, label)
                    };
                    self.panel(ui, r, &label, tex.as_ref(), edit, interactive);
                }
            });
    }
    fn panel(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        label: &str,
        tex: Option<&TextureHandle>,
        paint: bool,
        interactive: bool,
    ) {
        let p = ui.painter();
        p.rect_filled(area, 12, WHITE);
        p.rect_stroke(area, 12, stroke(1., LINE), StrokeKind::Inside);
        p.text(
            area.min + vec2(15., 19.),
            Align2::LEFT_CENTER,
            label,
            display(14.),
            INK,
        );
        let mut rect = area.shrink(9.);
        rect.min.y += 28.;
        match self.backdrop {
            0 => checker(p, rect, 16.),
            1 => {
                p.rect_filled(rect, 0, WHITE);
            }
            _ => {
                p.rect_filled(rect, 0, Color32::from_rgb(30, 39, 43));
            }
        }
        let Some(tex) = tex else {
            let retry = label.ends_with("unavailable") && rect.height() >= 92.;
            p.text(
                rect.center() - vec2(0., if retry { 20. } else { 0. }),
                Align2::CENTER_CENTER,
                if label == "Original unavailable" {
                    "Original missing or changed"
                } else if label.ends_with("unavailable") {
                    "Preview unavailable"
                } else {
                    "Loading preview…"
                },
                display(16.),
                MUTED,
            );
            if retry {
                let button = Rect::from_center_size(rect.center() + vec2(0., 20.), vec2(156., 35.));
                if ui
                    .put(
                        button,
                        Button::new(combined(SYNC, "Retry preview", 14., GREEN)).fill(WHITE),
                    )
                    .on_hover_text(
                        "Restore the same file in its original location, then try again.",
                    )
                    .clicked()
                {
                    self.thumbs.retry_failed();
                    ui.ctx().request_repaint();
                }
            }
            return;
        };
        let res = ui.interact(rect, ui.id().with(label), Sense::click_and_drag());
        let move_mode = !paint
            || self
                .retouch
                .as_ref()
                .is_some_and(|e| e.mode == EditMode::Move)
            || ui.input(|i| {
                i.key_down(Key::Space) || i.pointer.middle_down() || i.pointer.secondary_down()
            });
        if interactive && res.hovered() {
            let delta = ui.input(|i| i.smooth_scroll_delta.y);
            let old_zoom = self.zoom;
            self.zoom = (self.zoom * (delta * 0.006).exp()).clamp(1., 15.);
            if let Some(p) = res.hover_pos()
                && old_zoom != self.zoom
            {
                let cursor = (p - rect.center()) / rect.size();
                self.pan = cursor + (self.pan - cursor) * (self.zoom / old_zoom);
            }
            if move_mode {
                ui.ctx().set_cursor_icon(if res.dragged() {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                });
            }
        }
        if interactive && move_mode && res.dragged() {
            self.pan += res.drag_delta() / rect.size();
        }
        let limit = Vec2::splat((self.zoom - 1.) * 0.5);
        self.pan = self.pan.clamp(-limit, limit);
        let size = fit(rect, tex.size_vec2()).size() * self.zoom;
        let frame = Rect::from_center_size(rect.center() + self.pan * rect.size(), size);
        paint_texture(&p.with_clip_rect(rect), tex, frame);
        if paint && let Some(edit) = &mut self.retouch {
            edit.stroke(ui, &res, frame, rect, interactive && !move_mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_views_reveal_hidden_pixels_without_altering_the_source() {
        let rgb = [50, 80, 110, 255];
        assert_eq!(MaskView::Cutout.pixel(rgb, 12), [50, 80, 110, 12]);
        assert_eq!(MaskView::Alpha.pixel(rgb, 12), [12, 12, 12, 255]);
        assert_eq!(MaskView::Overlay.pixel(rgb, 255), rgb);
        let hidden = MaskView::Overlay.pixel(rgb, 0);
        assert!(hidden[0] > rgb[0] && hidden[1] < rgb[1] && hidden[3] == 255);
        assert_eq!(MaskView::Cutout.next().next().next().label(), "Cutout");
    }
    #[test]
    fn held_keys_and_platform_shortcuts_do_not_review_photos() {
        let press = |key, modifiers, repeat| {
            review_key(&[Event::Key {
                key,
                modifiers,
                repeat,
                pressed: true,
                physical_key: None,
            }])
        };
        assert_eq!(
            press(Key::A, Modifiers::NONE, false),
            Some((Mark::Approved, false))
        );
        assert_eq!(
            press(Key::F, Modifiers::SHIFT, false),
            Some((Mark::Flagged, true))
        );
        assert_eq!(press(Key::A, Modifiers::SHIFT, true), None);
        assert_eq!(press(Key::A, Modifiers::COMMAND, false), None);
        assert_eq!(press(Key::F, Modifiers::CTRL, false), None);
    }
}
