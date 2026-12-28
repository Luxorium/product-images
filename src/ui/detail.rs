use super::{
    App, Dialog,
    gallery::{State, review_status},
    widgets::*,
};
use crate::{
    brush::{Brush, Editor, Tool},
    review::Mark,
};
use eframe::egui::{Frame, *};

pub(super) struct Retouch {
    pub editor: Editor,
    brush: Brush,
    texture: TextureHandle,
    dragging: bool,
    pan: bool,
}
impl Retouch {
    pub fn new(editor: Editor, ctx: &Context) -> Self {
        let texture = ctx.load_texture("paint", preview(&editor), TextureOptions::LINEAR);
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
            pan: false,
        }
    }
    fn update(&mut self) {
        self.texture
            .set(preview(&self.editor), TextureOptions::LINEAR);
    }
    fn toolbar(&mut self, ui: &mut Ui, keys: bool) {
        let undo = keys && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z));
        let redo = keys
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y)
            });
        ui.horizontal_wrapped(|ui| {
            for (tool, icon, text) in [
                (Tool::Erase, ERASE, "Erase"),
                (Tool::Restore, RESTORE, "Restore"),
            ] {
                let active = !self.pan && self.brush.tool == tool;
                if ui
                    .selectable_label(
                        active,
                        combined(icon, text, 14., if active { GREEN } else { INK }),
                    )
                    .clicked()
                {
                    self.brush.tool = tool;
                    self.pan = false;
                }
            }
            if ui
                .selectable_label(self.pan, combined(PAN, "Move", 14., INK))
                .clicked()
            {
                self.pan = true;
            }
            ui.separator();
            ui.label(muted("Radius"));
            ui.spacing_mut().slider_width = 86.;
            ui.add(
                Slider::new(&mut self.brush.radius, 0.5..=512.)
                    .logarithmic(true)
                    .suffix(" px")
                    .max_decimals(1),
            );
            ui.label(muted("Softness"));
            ui.add(Slider::new(&mut self.brush.softness, 0.0..=1.0).max_decimals(2));
            if ui
                .add_enabled_ui(self.editor.can_undo(), |ui| tool(ui, UNDO, "Undo stroke"))
                .inner
                .clicked()
                || undo
            {
                self.editor.undo();
                self.update();
            }
            if ui
                .add_enabled_ui(self.editor.can_redo(), |ui| tool(ui, REDO, "Redo stroke"))
                .inner
                .clicked()
                || redo
            {
                self.editor.redo();
                self.update();
            }
        });
    }
    fn stroke(&mut self, ui: &mut Ui, res: &Response, rect: Rect, clip: Rect, allow: bool) {
        let pos = res.hover_pos().or_else(|| res.interact_pointer_pos());
        let paint = res.is_pointer_button_down_on() || res.clicked();
        if allow
            && let Some(xy) = pos
            && rect.contains(xy)
            && clip.contains(xy)
        {
            let scale = rect.width() / self.editor.original().width() as f32;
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
fn preview(e: &Editor) -> ColorImage {
    let im = e.original();
    let (w, h) = im.dimensions();
    let scale = (1800. / w.max(h) as f64).min(1.);
    let [a, b] = [w, h].map(|v| ((v as f64 * scale).round() as u32).max(1));
    let mut data = Vec::with_capacity((a * b * 4) as usize);
    for y in 0..b {
        for x in 0..a {
            let i = ((x * 2 + 1) * w / (2 * a)).min(w - 1);
            let j = ((y * 2 + 1) * h / (2 * b)).min(h - 1);
            let mut pixel = im.get_pixel(i, j).0;
            pixel[3] = e.mask().get_pixel(i, j)[0];
            data.extend_from_slice(&pixel);
        }
    }
    ColorImage::from_rgba_unmultiplied([a as usize, b as usize], &data)
}

impl App {
    fn exit_paint(&mut self) {
        if self.retouch.as_ref().is_some_and(|e| e.editor.can_undo()) {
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
    pub(super) fn compare(&mut self, ctx: &Context, n: usize) {
        if n >= self.rows.len() {
            self.detail = None;
            self.retouch = None;
            return;
        }
        let edit = self.retouch.is_some();
        let interactive = !self.busy() && self.dialog.is_none() && self.error.is_none();
        let key = |code| interactive && ctx.input(|i| i.key_pressed(code));
        if key(Key::Escape) {
            if edit {
                self.exit_paint();
            } else {
                self.detail = None;
                return;
            }
        }
        let state = review_status(&self.rows[n]);
        let failed = self.rows[n].item.error.is_some();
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
                ui.add_enabled_ui(!self.busy(), |ui| {
                    ui.horizontal(|ui| {
                        if edit {
                            if button(ui, BACK, "Cancel edit").clicked() {
                                self.exit_paint();
                            }
                        } else if button(ui, BACK, "Review").clicked() {
                            self.detail = None;
                        }
                        let label = &self.rows[n].item.input.label;
                        ui.label(title(
                            compact(label, if ui.available_width() > 950. { 56 } else { 27 }),
                            17.,
                        ))
                        .on_hover_text(label);
                        let State(icon, name, fg, bg) = state;
                        badge(ui, icon, name, fg, bg);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if edit {
                                if primary(ui, SAVE, "Save revision").clicked() {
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
                    if let Some(g) = self.rows[n].geometry() {
                        for text in &g.warnings {
                            ui.label(RichText::new(text).color(WARN).size(14.));
                        }
                    }
                    ui.add_enabled_ui(interactive, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if button(ui, RESTORE, "Edit mask").clicked() {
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
                            let marked = self.rows[n].mark;
                            if button(
                                ui,
                                FLAG,
                                if marked == Mark::Flagged {
                                    "Unflag  F"
                                } else {
                                    "Flag  F"
                                },
                            )
                            .clicked()
                                || key(Key::F)
                            {
                                self.mark(n, Mark::Flagged);
                            }
                            if primary(
                                ui,
                                CHECK,
                                if marked == Mark::Approved {
                                    "Unapprove  A"
                                } else {
                                    "Approve  A"
                                },
                            )
                            .clicked()
                                || key(Key::A)
                            {
                                self.mark(n, Mark::Approved);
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
                    if ui.available_width() > 185. {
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
                    let tex = self.thumbs.get(&self.rows[n].item.input.path, true);
                    let mut r = area;
                    r.max.x = area.left() + w;
                    self.panel(ui, r, "Original", tex.as_ref(), false, interactive);
                }
                if !failed {
                    let mut r = area;
                    r.min.x = r.right() - w;
                    let tex = if let Some(e) = &self.retouch {
                        Some(e.texture.clone())
                    } else {
                        self.folder
                            .as_ref()
                            .and_then(|d| self.rows[n].export(d))
                            .and_then(|path| self.thumbs.get(&path, true))
                    };
                    self.panel(
                        ui,
                        r,
                        if edit {
                            "Edit native cutout"
                        } else {
                            "Normalized"
                        },
                        tex.as_ref(),
                        edit,
                        interactive,
                    );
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
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Loading preview…",
                display(16.),
                MUTED,
            );
            return;
        };
        let res = ui.interact(rect, ui.id().with(label), Sense::click_and_drag());
        let move_mode = !paint
            || self.retouch.as_ref().is_some_and(|e| e.pan)
            || ui.input(|i| {
                i.key_down(Key::Space) || i.pointer.middle_down() || i.pointer.secondary_down()
            });
        if interactive && res.hovered() {
            let delta = ui.input(|i| i.smooth_scroll_delta.y);
            self.zoom = (self.zoom * (delta * 0.006).exp()).clamp(1., 15.);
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
