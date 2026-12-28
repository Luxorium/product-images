use eframe::egui::{self, text::LayoutJob, *};

pub const INK: Color32 = Color32::from_rgb(24, 44, 43);
pub const TEXT: Color32 = Color32::from_rgb(52, 73, 72);
pub const MUTED: Color32 = Color32::from_rgb(91, 111, 110);
pub const LINE: Color32 = Color32::from_rgb(217, 225, 223);
pub const SURFACE: Color32 = Color32::from_rgb(246, 248, 248);
pub const WHITE: Color32 = Color32::WHITE;
pub const GREEN: Color32 = Color32::from_rgb(12, 112, 88);
pub const SEA: Color32 = Color32::from_rgb(227, 245, 236);
pub const MINT: Color32 = Color32::from_rgb(154, 239, 192);
pub const PINE: Color32 = Color32::from_rgb(16, 49, 48);
pub const RAIL_TEXT: Color32 = Color32::from_rgb(202, 222, 217);
pub const RAIL_LABEL: Color32 = Color32::from_rgb(145, 177, 170);
pub const ACTIVE: Color32 = Color32::from_rgb(34, 79, 73);
pub const WARN: Color32 = Color32::from_rgb(155, 83, 10);
pub const PEACH: Color32 = Color32::from_rgb(255, 240, 214);
pub const RED: Color32 = Color32::from_rgb(167, 52, 53);
pub const ROSE: Color32 = Color32::from_rgb(255, 232, 230);
pub const BLUE: Color32 = Color32::from_rgb(48, 80, 148);
pub const ICE: Color32 = Color32::from_rgb(233, 240, 253);
pub const GRID: &str = "\u{e296}";
pub const IMAGES: &str = "\u{e836}";
pub const CHECK: &str = "\u{e182}";
pub const GOOD: &str = "\u{e184}";
pub const FLAG: &str = "\u{e244}";
pub const HISTORY: &str = "\u{e1a0}";
pub const SEARCH: &str = "\u{e30c}";
pub const PLUS: &str = "\u{e3d4}";
pub const MINUS: &str = "\u{e32a}";
pub const X: &str = "\u{e4f6}";
pub const PREV: &str = "\u{e138}";
pub const NEXT: &str = "\u{e13a}";
pub const BACK: &str = "\u{e058}";
pub const SHOP: &str = "\u{e470}";
pub const SYNC: &str = "\u{e094}";
pub const FOLDER: &str = "\u{e256}";
pub const LOCAL: &str = "\u{e24a}";
pub const PHOTO: &str = "\u{e2ca}";
pub const BROKEN: &str = "\u{e7a8}";
pub const PLAY: &str = "\u{e3d0}";
pub const PAUSE: &str = "\u{e39e}";
pub const STOP: &str = "\u{e46c}";
pub const RULES: &str = "\u{e434}";
pub const AI: &str = "\u{e610}";
pub const WAND: &str = "\u{e6b6}";
pub const ERASE: &str = "\u{e21e}";
pub const RESTORE: &str = "\u{e6f0}";
pub const EYE: &str = "\u{e220}";
pub const HELP: &str = "\u{e3e8}";
pub const UNDO: &str = "\u{e038}";
pub const REDO: &str = "\u{e036}";
pub const WARNING: &str = "\u{e4e2}";
pub const EXPORT: &str = "\u{e20c}";
pub const SAVE: &str = "\u{e248}";
pub const ZOOM: &str = "\u{e1ce}";
pub const BOX: &str = "\u{e390}";
pub const LOCK: &str = "\u{e40c}";
pub const GITHUB: &str = "\u{e576}";
pub const PAN: &str = "\u{e57e}";
pub const CHECKER: &str = "\u{e8c4}";
pub const TRASH: &str = "\u{e4a6}";
pub const EDIT: &str = "\u{e3b4}";
pub const STACK: &str = "\u{e466}";

pub fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "body".into(),
        FontData::from_static(include_bytes!("../../assets/Text.ttf")).into(),
    );
    fonts.font_data.insert(
        "headline".into(),
        FontData::from_static(include_bytes!("../../assets/Display.ttf")).into(),
    );
    fonts.font_data.insert(
        "icons".into(),
        FontData::from_static(include_bytes!("../../assets/Icons.ttf")).into(),
    );
    let mut fallbacks = fonts.families[&FontFamily::Proportional].clone();
    fallbacks.insert(0, "headline".to_string());
    fonts
        .families
        .insert(FontFamily::Name("display".into()), fallbacks);
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "body".into());
    fonts
        .families
        .insert(FontFamily::Name("symbols".into()), vec!["icons".into()]);
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Light);
    let mut style = Style {
        visuals: Visuals::light(),
        ..Default::default()
    };
    style.spacing.item_spacing = vec2(9., 8.);
    style.spacing.button_padding = vec2(12., 8.);
    style.spacing.interact_size = vec2(36., 32.);
    style.spacing.combo_width = 116.;
    style.spacing.icon_width = 17.;
    style.spacing.icon_width_inner = 12.;
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(15.));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(13.));
    style.text_styles.insert(TextStyle::Button, display(14.));
    style.text_styles.insert(TextStyle::Heading, display(24.));
    let v = &mut style.visuals;
    v.override_text_color = Some(TEXT);
    v.weak_text_color = Some(MUTED);
    v.hyperlink_color = GREEN;
    v.faint_bg_color = SURFACE;
    v.panel_fill = SURFACE;
    v.text_edit_bg_color = Some(WHITE);
    v.extreme_bg_color = Color32::from_rgb(211, 222, 218);
    v.window_fill = WHITE;
    v.window_stroke = stroke(1., LINE);
    v.window_corner_radius = 16.into();
    v.menu_corner_radius = 10.into();
    v.selection.bg_fill = Color32::from_rgb(168, 231, 202);
    v.selection.stroke = stroke(2., GREEN);
    v.warn_fg_color = WARN;
    v.error_fg_color = RED;
    v.interact_cursor = Some(CursorIcon::PointingHand);
    v.widgets.noninteractive.bg_stroke = stroke(1., LINE);
    v.widgets.noninteractive.fg_stroke.color = TEXT;
    for (w, bg, line) in [
        (&mut v.widgets.inactive, WHITE, LINE),
        (
            &mut v.widgets.hovered,
            SEA,
            Color32::from_rgb(134, 180, 166),
        ),
        (&mut v.widgets.active, SEA, GREEN),
        (&mut v.widgets.open, SEA, GREEN),
    ] {
        w.bg_fill = bg;
        w.weak_bg_fill = bg;
        w.bg_stroke = stroke(1., line);
        w.fg_stroke = stroke(1.5, INK);
        w.corner_radius = 8.into();
        w.expansion = 0.;
    }
    ctx.set_style(style);
}
pub fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}
pub fn display(n: f32) -> FontId {
    FontId::new(n, FontFamily::Name("display".into()))
}
pub fn symbols(n: f32) -> FontId {
    FontId::new(n, FontFamily::Name("symbols".into()))
}
pub fn title(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(display(size)).color(INK)
}
pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).size(13.5).color(MUTED)
}
pub fn glyph(text: &str, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(symbols(size)).color(color)
}
pub fn combined(icon: &str, label: &str, size: f32, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    if !icon.is_empty() {
        let mut format = TextFormat::simple(symbols(size + 4.), color);
        format.valign = Align::Center;
        job.append(icon, 0., format);
    }
    if !label.is_empty() {
        let mut format = TextFormat::simple(display(size), color);
        format.valign = Align::Center;
        job.append(label, if icon.is_empty() { 0. } else { 7. }, format);
    }
    job
}
pub fn primary(ui: &mut Ui, icon: &str, text: &str) -> Response {
    let btn = Button::new(combined(icon, text, 14.5, WHITE))
        .fill(GREEN)
        .stroke(Stroke::NONE)
        .min_size(vec2(0., 40.))
        .corner_radius(9);
    let res = ui.add(btn);
    if res.hovered() {
        ui.painter()
            .rect_filled(res.rect, 9, Color32::from_white_alpha(23));
    }
    res
}
pub fn button(ui: &mut Ui, icon: &str, text: &str) -> Response {
    ui.add(
        Button::new(combined(icon, text, 14., INK))
            .min_size(vec2(0., 38.))
            .corner_radius(9),
    )
}
pub fn flat(ui: &mut Ui, icon: &str, text: &str) -> Response {
    ui.add(
        Button::new(combined(icon, text, 14., GREEN))
            .frame_when_inactive(false)
            .min_size(vec2(0., 34.)),
    )
}
pub fn tool(ui: &mut Ui, icon: &str, hint: &str) -> Response {
    ui.add(Button::new(glyph(icon, 19., TEXT)).min_size(vec2(34., 34.)))
        .on_hover_text(hint)
}
pub fn chip(ui: &mut Ui, label: &str, active: bool) -> Response {
    let job = combined("", label, 13.5, if active { WHITE } else { TEXT });
    let mut b = Button::new(job).min_size(vec2(0., 32.)).corner_radius(16);
    if active {
        b = b.fill(PINE).stroke(Stroke::NONE)
    }
    ui.add(b)
}
pub fn card() -> Frame {
    Frame::new()
        .fill(WHITE)
        .stroke(stroke(1., LINE))
        .corner_radius(13)
        .inner_margin(16)
}
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(3.);
    ui.label(title(text, 16.));
}
pub fn badge(ui: &mut Ui, icon: &str, text: &str, fg: Color32, bg: Color32) {
    Frame::new()
        .fill(bg)
        .inner_margin(Margin::symmetric(8, 4))
        .corner_radius(7)
        .show(ui, |ui| {
            ui.label(combined(icon, text, 12.5, fg));
        });
}
pub fn blurb(ui: &mut Ui, icon: &str, text: &str) {
    Frame::new()
        .fill(SURFACE)
        .inner_margin(12)
        .corner_radius(9)
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.label(glyph(icon, 18., GREEN));
                ui.add(Label::new(RichText::new(text).size(14.).color(TEXT)).wrap());
            });
        });
}
pub fn inline_error(ui: &mut Ui, error: &str) {
    ui.colored_label(RED, error);
}
pub fn embedded(ctx: &Context, name: &'static str, data: &[u8]) -> TextureHandle {
    let image = image::load_from_memory(data)
        .expect("packaged artwork")
        .into_rgba8();
    ctx.load_texture(name, rgba(&image), TextureOptions::LINEAR)
}
pub fn rgba(photo: &image::RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([photo.width() as usize, photo.height() as usize], photo)
}
pub fn fit(rect: Rect, size: Vec2) -> Rect {
    let s = (rect.width() / size.x).min(rect.height() / size.y);
    Rect::from_center_size(rect.center(), size * s)
}
pub fn paint_texture(p: &Painter, tex: &TextureHandle, rect: Rect) {
    p.image(
        tex.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        WHITE,
    );
}
pub fn checker(p: &Painter, rect: Rect, tile: f32) {
    let clip = p.with_clip_rect(rect.intersect(p.clip_rect()));
    clip.rect_filled(rect, 0, Color32::from_gray(249));
    let alt = Color32::from_gray(233);
    for row in 0..(rect.height() / tile).ceil() as usize {
        for col in ((row % 2)..(rect.width() / tile).ceil() as usize).step_by(2) {
            clip.rect_filled(
                Rect::from_min_size(
                    rect.min + vec2(col as f32 * tile, row as f32 * tile),
                    Vec2::splat(tile),
                ),
                0,
                alt,
            );
        }
    }
}
/// Count regular plurals in short status messages.
pub fn quantity(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

pub fn compact(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut r: String = text.chars().take(max.saturating_sub(1)).collect();
    r.push('…');
    r
}
