//! Shared export settings for catalog standards, batches and cutout reuse.
//! The inspection backdrop in the mask editor never writes to this draft.
mod preview;

use super::{App, Dialog, widgets::*};
use crate::{
    model::Options,
    preset::{Format, Preset, parse_color},
};
use anyhow::{Context as _, Result};
use eframe::egui::*;
pub(super) use preview::{Source, Subject};

type Rgb = [u8; 3];
const BLACK: Rgb = [0; 3];
const PAPER: Rgb = [255; 3];
const CREAM: Rgb = [244, 235, 218];
const COLORS: [Rgb; 8] = [
    CREAM,
    [223, 230, 224],
    [218, 233, 245],
    [229, 220, 241],
    [251, 224, 226],
    [229, 190, 156],
    [53, 76, 78],
    [34, 40, 54],
];

pub(super) fn label(preset: &Preset) -> String {
    match preset.background {
        None => "Transparent".into(),
        Some(PAPER) => "White".into(),
        Some(BLACK) => "Black".into(),
        Some(rgb) => hex_color(rgb),
    }
}

fn hex_color(rgb: Rgb) -> String {
    format!("#{}", hex::encode_upper(rgb))
}

struct Colors {
    custom: bool,
    rgb: Rgb,
    text: String,
}

impl Colors {
    fn new(p: &Preset, recent: &[Rgb]) -> Self {
        let value = p.background.filter(|&c| !matches!(c, BLACK | PAPER));
        let rgb = value.or_else(|| recent.first().copied()).unwrap_or(CREAM);
        Self {
            custom: value.is_some(),
            text: hex_color(rgb),
            rgb,
        }
    }
    fn select(&mut self, p: &mut Preset, color: Option<Rgb>, custom: bool) {
        if let Some(rgb) = color.filter(|_| custom) {
            self.rgb = rgb;
        }
        self.text = hex_color(self.rgb);
        self.custom = custom;
        p.background = color;
        if p.format == Format::Jpeg && color.is_none() {
            p.format = Format::Png;
        }
    }
    fn format(&mut self, p: &mut Preset, format: Format) {
        if format == Format::Jpeg && p.background.is_none() {
            self.select(p, Some(PAPER), false);
        }
        p.format = format;
    }
    fn typed(&self) -> Option<Rgb> {
        let raw = self.text.trim();
        let hex = raw.strip_prefix('#').unwrap_or(raw);
        if hex.len() != 6 {
            return None;
        }
        parse_color(raw).ok().flatten()
    }
    fn valid(&self) -> bool {
        !self.custom || self.typed() == Some(self.rgb)
    }

    fn controls(&mut self, ui: &mut Ui, p: &mut Preset, recent: &[Rgb]) {
        ui.spacing_mut().item_spacing = vec2(7., 7.);
        ui.label(title("Export background", 16.));
        let width = (ui.available_width() - 8.) * 0.5;
        for pair in [
            [("Transparent", None), ("White", Some(PAPER))],
            [("Black", Some(BLACK)), ("Custom", Some(self.rgb))],
        ] {
            ui.horizontal(|ui| {
                for (name, color) in pair {
                    let custom = name == "Custom";
                    let active = if custom {
                        self.custom
                    } else {
                        !self.custom && p.background == color
                    };
                    if swatch(ui, color, name, width, active).clicked() {
                        self.select(p, color, custom);
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            if ui
                .color_edit_button_srgb(&mut self.rgb)
                .on_hover_text("Choose a custom color")
                .changed()
            {
                self.select(p, Some(self.rgb), true);
            }
            let field = ui
                .add(
                    TextEdit::singleline(&mut self.text)
                        .desired_width(85.)
                        .margin(Margin::symmetric(5, 6))
                        .hint_text("#RRGGBB"),
                )
                .on_hover_text("Paste a six-digit hex color");
            if field.changed() {
                self.custom = true;
                if let Some(color) = self.typed() {
                    self.rgb = color;
                    p.background = Some(color);
                }
            }
            let here = recent.iter().take(5).copied();
            let defaults = COLORS
                .into_iter()
                .filter(|c| !recent.iter().take(5).any(|r| r == c));
            for color in here.chain(defaults).take(6) {
                if swatch(
                    ui,
                    Some(color),
                    "",
                    26.,
                    self.custom && p.background == Some(color),
                )
                .on_hover_text(hex_color(color))
                .clicked()
                {
                    self.select(p, Some(color), true);
                }
            }
        });
        if !self.valid() {
            inline_error(ui, "Enter six hex digits, for example #2758A4.");
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 8.;
            for (format, name) in [
                (Format::Png, "PNG"),
                (Format::Webp, "WebP"),
                (Format::Jpeg, "JPEG"),
            ] {
                let hint = match format {
                    Format::Jpeg => "JPEG needs a solid color. Transparent switches to white.",
                    Format::Png => "Lossless PNG with optional transparency",
                    Format::Webp => "Lossless WebP with optional transparency",
                };
                if chip(ui, name, p.format == format)
                    .on_hover_text(hint)
                    .clicked()
                {
                    self.format(p, format);
                }
            }
            if p.format == Format::Jpeg {
                ui.add(
                    DragValue::new(&mut p.quality)
                        .range(1..=100)
                        .prefix("Quality "),
                );
            }
        });
        ui.label(muted(if p.format == Format::Jpeg {
            "JPEG is solid. Transparent switches to PNG."
        } else {
            "Full-resolution cutouts stay separate."
        }));
    }
}

fn swatch(ui: &mut Ui, fill: Option<Rgb>, name: &str, width: f32, active: bool) -> Response {
    let compact = name.is_empty();
    let (rect, r) =
        ui.allocate_exact_size(vec2(width, if compact { 26. } else { 38. }), Sense::click());
    let description = if compact {
        fill.map(hex_color).unwrap_or_default()
    } else {
        name.into()
    };
    r.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            &description,
        )
    });
    let painter = ui.painter();
    let over = r.hovered() || r.has_focus();
    painter.rect_filled(rect, 8, if active || over { SEA } else { WHITE });
    let pos = if compact {
        rect.center()
    } else {
        pos2(rect.left() + 21., rect.center().y)
    };
    let sample = Rect::from_center_size(pos, Vec2::splat(21.));
    if let Some([red, green, blue]) = fill {
        painter.rect_filled(sample, 5, Color32::from_rgb(red, green, blue));
    } else {
        checker(painter, sample, 5.);
    }
    painter.rect_stroke(
        sample,
        4,
        stroke(1., Color32::from_black_alpha(40)),
        StrokeKind::Inside,
    );
    if !compact {
        painter.text(
            pos + vec2(19., 0.),
            Align2::LEFT_CENTER,
            name,
            display(14.),
            if active { GREEN } else { INK },
        );
        if active {
            painter.text(
                pos2(rect.right() - 16., pos.y),
                Align2::CENTER_CENTER,
                CHECK,
                symbols(16.),
                GREEN,
            );
        }
    }
    if !compact || active || over {
        painter.rect_stroke(
            rect,
            8,
            stroke(
                if active { 1.6 } else { 1. },
                if active || over { GREEN } else { LINE },
            ),
            StrokeKind::Inside,
        );
    }
    r
}

pub(super) struct Studio {
    colors: Colors,
    ids: Vec<usize>,
    index: usize,
    preview: preview::Preview,
}

impl Studio {
    pub fn new(ctx: &Context) -> Self {
        Self {
            colors: Colors::new(&Preset::default(), &[]),
            ids: vec![],
            index: 0,
            preview: preview::Preview::new(ctx),
        }
    }
    pub fn reset_colors(&mut self, p: &Preset, recent: &[Rgb]) {
        self.colors = Colors::new(p, recent);
    }
    pub fn valid(&self) -> bool {
        self.colors.valid()
    }
    pub fn finish(&mut self, ctx: &Context, subject: Subject) {
        self.preview.finish(ctx, subject);
    }
}

impl App {
    pub(super) fn begin_layout(&mut self, dialog: &Dialog) {
        self.preset_draft = if matches!(dialog, Dialog::Reuse | Dialog::Recolor(_)) {
            self.manifest
                .as_ref()
                .map(|m| &m.preset)
                .unwrap_or(&self.prefs.preset)
        } else {
            &self.prefs.preset
        }
        .clone();
        self.background
            .reset_colors(&self.preset_draft, &self.prefs.recent_colors);
        self.layout_sources(dialog);
    }

    pub(super) fn layout_sources(&mut self, dialog: &Dialog) {
        self.background.ids = match dialog {
            Dialog::Recolor(i) => vec![*i],
            Dialog::Run => self
                .photos
                .iter()
                .enumerate()
                .filter_map(|(i, p)| (p.selected && p.eligible()).then_some(i))
                .collect(),
            Dialog::Reprocess => self.review_indices(),
            Dialog::Reuse => self
                .review_indices()
                .into_iter()
                .filter(|&i| self.rows[i].item.error.is_none())
                .collect(),
            _ => vec![],
        };
        self.background.index = 0;
        self.layout_photo(dialog);
    }

    fn layout_photo(&mut self, dialog: &Dialog) {
        let load = |&i: &usize| -> Result<Source> {
            match dialog {
                Dialog::Run => {
                    let input = self.photos[i].input.as_ref().context("Missing photo")?;
                    Source::pinned(input, self.options_for_selection())
                }
                Dialog::Reprocess => {
                    let m = self.manifest.as_ref().context("Missing batch")?;
                    Source::pinned(&self.rows[i].original(m)?, self.options.clone())
                }
                _ => {
                    let folder = self.folder.as_deref().context("Missing folder")?;
                    let input = self.rows[i].reuse(folder)?;
                    Source::pinned(
                        &input,
                        Options {
                            model: "frame".into(),
                            ..Default::default()
                        },
                    )
                }
            }
        };
        let source = self
            .background
            .ids
            .get(self.background.index)
            .map(load)
            .transpose();
        self.background.preview.set(source);
    }

    pub(super) fn background_form(&mut self, ui: &mut Ui) {
        self.background.preview.update(&self.ctx);
        let count = self.background.ids.len();
        let mut next = None;
        let mut infer = false;
        let busy = self.busy();
        let p = &mut self.preset_draft;
        ui.horizontal_top(|ui| {
            let side = 210.;
            let width = ui.available_width() - side - 18.;
            let studio = &mut self.background;
            ui.vertical(|ui| {
                ui.set_width(side);
                let (area, _) = ui.allocate_exact_size(vec2(side, 182.), Sense::hover());
                studio.preview.draw(ui, area, p);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding.x = 6.;
                    ui.spacing_mut().item_spacing.x = 5.;
                    if count > 1
                        && ui
                            .add_enabled_ui(!busy, |ui| tool(ui, PREV, "Previous preview"))
                            .inner
                            .clicked()
                    {
                        next = Some((studio.index + count - 1) % count);
                    }
                    let caption = studio.preview.caption();
                    let size = if count > 1 { side - 80. } else { side };
                    ui.add_sized(
                        vec2(size, 32.),
                        Label::new(muted(caption)).truncate().halign(Align::Center),
                    )
                    .on_hover_text(caption);
                    if count > 1
                        && ui
                            .add_enabled_ui(!busy, |ui| tool(ui, NEXT, "Next preview"))
                            .inner
                            .clicked()
                    {
                        next = Some((studio.index + 1) % count);
                    }
                });
            });
            ui.add_space(0.);
            ui.vertical(|ui| {
                ui.set_width(width);
                studio.colors.controls(ui, p, &self.prefs.recent_colors);
            });
        });
        if self.background.preview.needs_model() {
            ui.horizontal(|ui| {
                if busy {
                    if let Some(task) = &self.task
                        && button(ui, STOP, "Stop preview").clicked()
                    {
                        task.ctrl.cancel();
                    }
                    ui.add(Label::new(muted(&self.message)).truncate())
                        .on_hover_text(&self.message);
                } else if self.background.preview.can_infer() {
                    let caption = format!("Preview photo {} of {count}", self.background.index + 1);
                    infer = button(ui, EYE, &caption).clicked();
                    let label = self
                        .background
                        .preview
                        .source
                        .as_ref()
                        .map(|s| s.label.as_str())
                        .unwrap_or_default();
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.;
                        ui.add(Label::new(title(label, 14.)).truncate())
                            .on_hover_text(label);
                        ui.label(muted("Runs locally. Missing weights will download."));
                    });
                } else {
                    ui.label(muted("Local adapters run only when you start processing."));
                }
            });
        }
        if let Some(i) = next
            && let Some(d) = self.dialog.clone()
        {
            self.background.index = i;
            self.layout_photo(&d);
            self.dialog_error = None;
            ui.ctx().request_repaint();
        }
        if infer && let Some(source) = self.background.preview.source.clone() {
            self.preview_photo(source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        imaging,
        preset::{Anchor, Size, Upscale},
        ui::work::Prefs,
    };

    #[test]
    fn changing_export_format_always_keeps_a_valid_background() {
        let mut p = Preset::default();
        let mut c = Colors::new(&p, &[]);
        c.format(&mut p, Format::Jpeg);
        assert_eq!(p.background, Some(PAPER));
        assert_eq!(label(&p), "White");
        c.select(&mut p, Some(BLACK), false);
        c.format(&mut p, Format::Webp);
        assert_eq!(label(&p), "Black");
        c.select(&mut p, None, false);
        assert_eq!(p.format, Format::Webp);
        c.select(&mut p, Some([0, 12, 14]), true);
        assert_eq!(c.text, "#000C0E");
        c.format(&mut p, Format::Jpeg);
        assert_eq!(p.background, Some([0, 12, 14]));
        assert!(c.valid());
        for bad in ["#000", " #zzzzzz ", "#00000000", "##001122", "black", ""] {
            c.text = bad.into();
            assert!(!c.valid());
        }
        c.select(&mut p, None, false);
        assert!(c.valid());
        assert_eq!(p.format, Format::Png);
        assert_eq!(p.background, None);
        assert_eq!(c.rgb, [0, 12, 14]);
    }

    #[test]
    fn scaled_preview_uses_the_normalizers_layout_and_size_policy() {
        let photo = image::RgbaImage::from_pixel(45, 79, image::Rgba([73, 4, 1, 200]));
        for horizontal in [Anchor::Start, Anchor::End, Anchor::Center] {
            for upscale in [Upscale::Warn, Upscale::Never, Upscale::Hold] {
                let p = Preset {
                    canvas: [310, 153],
                    subject: Size::Percent(88),
                    margin: 6,
                    horizontal,
                    vertical: Anchor::End,
                    upscale,
                    ..Default::default()
                };
                let placed = imaging::placement([45, 79], &p);
                let saved = imaging::normalize(&photo, &p);
                if upscale == Upscale::Hold {
                    assert!(placed.is_err() && saved.is_err());
                } else {
                    let g = saved.unwrap().1;
                    assert_eq!(placed.unwrap(), (g.offset, g.subject));
                }
            }
        }
    }

    #[test]
    fn batch_drafts_and_inspection_surfaces_leave_catalog_defaults_intact() {
        let mut app = App::new(Context::default(), Prefs::default(), vec![], None);
        app.prefs.preset.background = Some(PAPER);
        app.prefs.recent_colors = vec![[9, 8, 7]];
        app.backdrop = 2;
        app.modal(Dialog::Run);
        assert_eq!(app.preset_draft.background, Some(PAPER));
        assert_eq!(app.background.colors.rgb, [9, 8, 7]);
        app.background
            .colors
            .select(&mut app.preset_draft, Some(BLACK), false);
        assert_eq!(app.preset_draft.background, Some(BLACK));
        assert_eq!(app.backdrop, 2);
        app.modal(Dialog::Standards);
        assert_eq!(app.preset_draft.background, Some(PAPER));
        assert_eq!(app.prefs.preset.background, Some(PAPER));
    }
}
