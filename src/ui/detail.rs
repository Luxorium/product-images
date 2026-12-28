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
    brush_at: Option<Pos2>,
    mode: EditMode,
    points: Vec<[f32; 2]>,
    vertex: Option<usize>,
    view: MaskView,
    note: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditMode {
    Brush,
    Piece,
    Gap,
    Box,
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
        let blank = editor.mask().as_raw().iter().all(|&v| v == 0);
        let view = if blank {
            MaskView::Overlay
        } else {
            MaskView::Cutout
        };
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
            brush_at: None,
            mode: if blank {
                EditMode::Outline
            } else {
                EditMode::Brush
            },
            points: Vec::new(),
            vertex: None,
            view,
            note: blank.then(|| "Outline the product, then choose Restore inside.".into()),
        }
    }
    fn update(&mut self) {
        self.texture
            .set(preview(&self.editor, self.view), TextureOptions::LINEAR);
    }
    fn tool_mode(&mut self, mode: EditMode) {
        self.editor.finish();
        self.brush_at = None;
        self.vertex = None;
        self.mode = mode;
        self.note = None;
    }
    fn clear_outline(&mut self) -> bool {
        if self.points.is_empty() {
            return false;
        }
        self.points.clear();
        self.vertex = None;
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
                self.vertex = None;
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
        } else {
            ui.label(muted("Click to add a point. Drag a corner to move it."));
        }
    }
    fn toolbar(&mut self, ui: &mut Ui, keys: bool) {
        // Reserve both rows even before the first point. A changing footer
        // moves the photo under the pointer while drawing an outline.
        ui.set_min_height(80.);
        ui.spacing_mut().button_padding.x = 8.;
        ui.spacing_mut().item_spacing.x = 7.;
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
        let gap = shortcut(Key::G);
        let outline = shortcut(Key::P);
        let trace = shortcut(Key::B);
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
                .selectable_label(self.mode == EditMode::Gap, "Fill gap")
                .on_hover_text("Restore an enclosed hole, such as missing print on a label (G).")
                .clicked() || gap
            {
                self.tool_mode(EditMode::Gap);
                self.view = MaskView::Overlay;
                self.update();
            }
            if ui
                .selectable_label(self.mode == EditMode::Outline, "Outline")
                .on_hover_text("Click around a box, prop or missing area. Erase, restore or keep the inside (P).")
                .clicked() || outline
            {
                self.tool_mode(EditMode::Outline);
            }
            if ui
                .selectable_label(self.mode == EditMode::Box, "Trace box")
                .on_hover_text("Find four corners of a separate box on a plain background. Check the outline before applying it (B).")
                .clicked() || trace
            {
                self.tool_mode(EditMode::Box);
                self.view = MaskView::Overlay;
                self.update();
            }
            if ui
                .selectable_label(self.mode == EditMode::Move, combined(PAN, "Move", 14., INK))
                .clicked()
            {
                self.tool_mode(EditMode::Move);
            }
            ui.separator();
            if ui
                .add_enabled_ui(self.editor.can_undo(), |ui| tool(ui, UNDO, "Undo mask edit"))
                .inner
                .clicked()
                || undo
            {
                self.editor.undo();
                self.brush_at = None;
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
                self.brush_at = None;
                self.note = None;
                self.update();
            }
        });
        ui.horizontal(|ui| {
            if self.mode == EditMode::Brush {
                ui.label(muted("Radius"));
                ui.spacing_mut().slider_width = 152.;
                ui.visuals_mut().widgets.inactive.bg_fill = LINE;
                ui.visuals_mut().slider_trailing_fill = true;
                ui.add(
                    Slider::new(&mut self.brush.radius, 0.5..=512.)
                        .logarithmic(true)
                        .suffix(" px")
                        .max_decimals(1),
                )
                .on_hover_text("Use [ or ] to resize the brush");
                ui.label(muted("Softness"));
                ui.add(Slider::new(&mut self.brush.softness, 0.0..=1.0).max_decimals(2));
            } else {
                let hint = match self.mode {
                    EditMode::Piece => "Click a disconnected area to remove it.",
                    EditMode::Gap => {
                        "Click a gap surrounded by the product to restore the original pixels."
                    }
                    EditMode::Outline => "Click at least three corners. Drag a point to adjust it.",
                    EditMode::Box => "Click inside a separate box on a plain background.",
                    EditMode::Move => "Drag to move the photo. Scroll to zoom.",
                    EditMode::Brush => unreachable!(),
                };
                ui.label(muted(self.note.as_deref().unwrap_or(hint)));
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
        let to_source = |p: Pos2| {
            let q = ((p - rect.min) / rect.size() * size).clamp(Vec2::ZERO, size);
            [q.x, q.y]
        };
        let to_screen = |&[x, y]: &[f32; 2]| rect.min + vec2(x, y) / size * rect.size();
        let hit = |pos: Pos2| {
            self.points
                .iter()
                .map(to_screen)
                .enumerate()
                .map(|(i, p)| (i, p.distance_sq(pos)))
                .filter(|(_, d)| *d <= 8. * 8.)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };
        let hover = cursor.and_then(hit);
        let release = res.drag_stopped_by(PointerButton::Primary);
        if !allow || !(res.dragged_by(PointerButton::Primary) || release) {
            self.vertex = None;
        } else if res.drag_started_by(PointerButton::Primary) {
            self.vertex = ui.input(|i| i.pointer.press_origin()).and_then(hit);
        }
        if let Some(n) = self.vertex
            && let Some(p) = res.interact_pointer_pos()
        {
            self.points[n] = to_source(clip.clamp(p));
            self.note = None;
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if hover.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        } else if let Some(p) = cursor {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if res.clicked() {
                // Store native coordinates so a zoom or pan never moves a vertex.
                let point = to_source(p);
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
        let positions: Vec<_> = self.points.iter().map(to_screen).collect();
        let line = |a, b, tint| {
            draw.line_segment([a, b], stroke(3., PINE));
            draw.line_segment([a, b], stroke(1.5, tint));
        };
        if let Some(&last) = positions.last() {
            if positions.len() >= 3 {
                line(last, positions[0], WHITE);
            }
            if self.vertex.is_none()
                && hover.is_none()
                && let Some(p) = cursor
            {
                draw.line_segment([last, p], stroke(1.5, GREEN));
            }
        }
        for pair in positions.windows(2) {
            line(pair[0], pair[1], MINT);
        }
        for (i, p) in positions.into_iter().enumerate() {
            let active = Some(i) == self.vertex.or(hover);
            draw.circle(
                p,
                if active { 6. } else { 4. },
                if active { MINT } else { WHITE },
                stroke(1.8, GREEN),
            );
        }
        if release {
            self.vertex = None;
        }
    }
    fn stroke(&mut self, ui: &mut Ui, res: &Response, rect: Rect, clip: Rect, allow: bool) {
        if self.mode == EditMode::Outline {
            self.outline(ui, res, rect, clip, allow);
            return;
        }
        let released = self.brush_at.is_some()
            && ui.input(|i| i.pointer.button_released(PointerButton::Primary));
        let pos = if released {
            ui.input(|i| {
                i.events.iter().rev().find_map(|event| match event {
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        ..
                    } => Some(*pos),
                    _ => None,
                })
            })
        } else {
            res.hover_pos().or_else(|| res.interact_pointer_pos())
        };
        let down = res.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        if allow
            && let Some(xy) = pos
            && rect.contains(xy)
            && clip.contains(xy)
        {
            let scale = rect.width() / self.editor.original().width() as f32;
            if self.mode == EditMode::Box {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                if res.clicked() {
                    let q = (xy - rect.min) / rect.size();
                    let (w, h) = self.editor.original().dimensions();
                    if let Some(corners) = self
                        .editor
                        .trace_box((q.x * w as f32) as u32, (q.y * h as f32) as u32)
                    {
                        self.tool_mode(EditMode::Outline);
                        self.points.extend(corners);
                    } else {
                        self.note = Some(
                            "No clear box here. Click a contrasting area or draw an outline."
                                .into(),
                        );
                    }
                }
                return;
            }
            if matches!(self.mode, EditMode::Piece | EditMode::Gap) {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                if res.clicked() {
                    let point = (xy - rect.min) / scale;
                    let at = (point.x as u32, point.y as u32);
                    let fill = self.mode == EditMode::Gap;
                    let result = if fill {
                        self.editor.fill_gap(at.0, at.1)
                    } else {
                        self.editor.erase_piece(at.0, at.1)
                    };
                    self.note = Some(match result {
                        Ok(0) if fill => {
                            "Click a transparent or faint area inside the product.".into()
                        }
                        Ok(0) => "This point is already transparent.".into(),
                        Ok(_) => {
                            self.update();
                            if fill {
                                "Gap filled. Check the result or undo.".into()
                            } else {
                                "Piece removed. Undo to restore it.".into()
                            }
                        }
                        Err(err) => err.to_string(),
                    });
                }
                return;
            }
            let radius = self.brush.radius * scale;
            let cursor = ui.painter().with_clip_rect(clip);
            cursor.circle_stroke(xy, radius + 1., stroke(1.5, Color32::BLACK));
            cursor.circle_stroke(xy, radius, stroke(1.5, WHITE));
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if down || res.clicked() || released {
                let point = ((xy - rect.min) / scale).to_pos2();
                if self.brush_at != Some(point) {
                    let previous = self.brush_at.replace(point).unwrap_or(point);
                    self.editor.paint([point.x, point.y], &self.brush);
                    let dirty = Rect::from_two_pos(previous, point).expand(self.brush.radius + 1.);
                    let (offset, pixels) = preview_area(&self.editor, self.view, dirty);
                    self.texture
                        .set_partial(offset, pixels, TextureOptions::LINEAR);
                    ui.ctx().request_repaint();
                }
                if down && !released {
                    return;
                }
            }
        }
        if self.brush_at.take().is_some() {
            self.editor.finish();
        }
    }
}

// Keep the working mask at input resolution. A bounded texture keeps brush strokes
// responsive even when the original is too large for an integrated GPU texture.
fn preview(e: &Editor, view: MaskView) -> ColorImage {
    preview_area(e, view, Rect::EVERYTHING).1
}

// A stroke only needs to repaint its own part of the texture. Keep the same
// native sampling grid as a full redraw, including at non-integral scales.
fn preview_area(e: &Editor, view: MaskView, dirty: Rect) -> ([usize; 2], ColorImage) {
    let im = e.original();
    let (w, h) = im.dimensions();
    let scale = (1800. / w.max(h) as f64).min(1.);
    let [a, b] = [w, h].map(|v| ((v as f64 * scale).round() as u32).max(1));
    let limits = |min: f32, max: f32, extent: u32, display: u32| {
        let scale = display as f32 / extent as f32;
        let start = ((min * scale).floor() as u32).min(display - 1);
        let end = ((max * scale).ceil() as u32).clamp(start + 1, display);
        start..end
    };
    let xs = limits(dirty.left(), dirty.right(), w, a);
    let ys = limits(dirty.top(), dirty.bottom(), h, b);
    let size = [xs.len(), ys.len()];
    let offset = [xs.start as usize, ys.start as usize];
    let mut data = Vec::with_capacity(size[0] * size[1] * 4);
    for y in ys {
        for x in xs.clone() {
            let i = ((x * 2 + 1) * w / (2 * a)).min(w - 1);
            let j = ((y * 2 + 1) * h / (2 * b)).min(h - 1);
            let pixel = view.pixel(im.get_pixel(i, j).0, e.mask().get_pixel(i, j)[0]);
            data.extend_from_slice(&pixel);
        }
    }
    (offset, ColorImage::from_rgba_unmultiplied(size, &data))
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
    pub(super) fn navigate(&mut self, dest: Option<usize>) {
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
            let after = self.review_order.position(&self.rows, &visible, n).after;
            let pending = |&i: &usize| {
                i != n && self.rows[i].item.error.is_none() && self.rows[i].mark == Mark::Pending
            };
            self.detail = visible[after..]
                .iter()
                .chain(&visible[..after])
                .copied()
                .find(pending);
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
        let failed = self.rows[n].item.error.is_some();
        let state = if failed && edit {
            State(EDIT, "Draw mask", BLUE, ICE)
        } else {
            review_status(&self.rows[n])
        };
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
        let pos = self.review_order.position(&self.rows, &visible, n);
        let index = pos
            .current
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
                                        primary(
                                            ui,
                                            SAVE,
                                            if failed { "Save mask" } else { "Save revision" },
                                        )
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
                                    .add_enabled_ui(pos.next.is_some(), |ui| {
                                        tool(ui, NEXT, "Next (→)")
                                    })
                                    .inner
                                    .clicked()
                                    || key(Key::ArrowRight)
                                {
                                    self.navigate(pos.next);
                                }
                                ui.label(title(index, 14.));
                                if ui
                                    .add_enabled_ui(pos.previous.is_some(), |ui| {
                                        tool(ui, PREV, "Previous (←)")
                                    })
                                    .inner
                                    .clicked()
                                    || key(Key::ArrowLeft)
                                {
                                    self.navigate(pos.previous);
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
                if let Some(e) = &mut self.retouch {
                    ui.add_enabled_ui(interactive, |ui| e.toolbar(ui, interactive));
                } else if let Some(err) = &self.rows[n].item.error {
                    ScrollArea::vertical().max_height(105.).show(ui, |ui| {
                        inline_error(ui, err);
                    });
                    let row = &self.rows[n];
                    let input = &row.item.input;
                    let hash = row.source_hash(self.manifest.as_ref());
                    let ready = hash.is_some() && !self.thumbs.failed(&input.path, true, hash);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled_ui(ready && interactive && !self.busy(), |ui|
                            button(ui, EDIT, "Draw mask")
                        ).inner.on_hover_text("Start with a blank mask and reveal the product by hand.")
                            .on_disabled_hover_text("Restore the original photo and retry the preview first.")
                            .clicked() {
                            self.edit_mask(n);
                        }
                        ui.label(muted("Use the original photo and this batch’s image standards."));
                    });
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
                        let count = self.rows[n].item.input.listing_count();
                        let dimensions = self.rows[n].geometry().map(|g| {
                            muted(format!(
                                "{} × {}  →  {} × {}   ({:.2}×)",
                                g.trimmed[0], g.trimmed[1], g.subject[0], g.subject[1], g.scale
                            ))
                        });
                        let mut inline = dimensions;
                        let wide = 790. + if count > 0 { 150. } else { 0. }
                            + if self.rows[n].edited() { 165. } else { 0. };
                        if ui.available_width() < wide {
                            if let Some(info) = inline.take() {
                                ui.label(info);
                            }
                            ui.spacing_mut().button_padding.x = 7.;
                            ui.spacing_mut().item_spacing.x = 6.;
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                            if ui.add_enabled_ui(!self.busy(), |ui| button(ui, RESTORE, "Edit mask"))
                                .inner.clicked() {
                                self.edit_mask(n);
                            }
                            if ui.add_enabled_ui(!self.busy(), |ui| button(ui, CHECKER, "Background"))
                                .inner.on_hover_text("Make a new version of this photo from its latest cutout").clicked() {
                                self.modal(Dialog::Recolor(n));
                            }
                            if self.rows[n].edit.is_some()
                                && button(ui, UNDO, "Original mask").clicked()
                                && let Some(dir) = &self.folder
                                && let Err(e) = self.rows[n].decide(dir, Mark::Pending, None)
                            {
                                self.error = Some(e.to_string());
                            }
                            if let Some(info) = inline {
                                ui.label(info);
                            }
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
                    if !failed || edit {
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
                    ui.label(muted("View only")).on_hover_text(
                        "These colors help inspect edges. Use Background to change an export.",
                    );
                    for (k, label) in ["Grid", "White", "Dark"].into_iter().enumerate() {
                        if chip(ui, label, self.backdrop == k)
                            .on_hover_text("Inspection only. Saved images stay unchanged.")
                            .clicked()
                        {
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
                let split = self.show_original && (!failed || edit);
                let w = if split {
                    (area.width() - 14.) * 0.5
                } else {
                    area.width()
                };
                if split || (failed && !edit) {
                    let item = &self.rows[n].item;
                    let hash = self.rows[n].source_hash(self.manifest.as_ref());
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
                if !failed || edit {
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
                        let saved = self.manifest.as_ref().map_or_else(
                            || "Normalized".to_owned(),
                            |m| super::background::label(&m.preset),
                        );
                        let label = if missing {
                            "Result unavailable".into()
                        } else if self.rows[n].edit.is_some() {
                            format!("Export: {saved}  ·  Edited mask")
                        } else if let Some(source) = self.rows[n].item.mask_source {
                            format!("Export: {saved}  ·  {}", source.label())
                        } else {
                            format!("Export: {saved}")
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
    fn partial_brush_preview_matches_an_entire_redraw() {
        let src =
            image::RgbaImage::from_fn(2079, 68, |x, y| image::Rgba([x as u8, y as u8, 42, 255]));
        let mut e = Editor::new(src.clone(), &src).unwrap();
        let brush = Brush {
            radius: 6.4,
            ..Brush::default()
        };
        let mut canvas = preview(&e, MaskView::Overlay);
        let mut first = pos2(0., 0.);
        for p in [first, pos2(78.3, 56.7), pos2(2078.5, 65.), pos2(2079., 68.)] {
            e.paint([p.x, p.y], &brush);
            let dirty = Rect::from_two_pos(first, p).expand(brush.radius + 1.);
            let ([x, y], patch) = preview_area(&e, MaskView::Overlay, dirty);
            for row in 0..patch.height() {
                for col in 0..patch.width() {
                    canvas[(x + col, y + row)] = patch[(col, row)];
                }
            }
            assert_eq!(canvas.pixels, preview(&e, MaskView::Overlay).pixels);
            first = p;
        }
    }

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
