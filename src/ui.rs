mod detail;
mod dialogs;
mod gallery;
mod thumbs;
mod widgets;
mod work;

use crate::{
    APP_NAME, VERSION,
    batch::Manifest,
    model::Options,
    preset::Preset,
    review::{Entry, Mark},
    shopify::Store,
};
use anyhow::Result;
use eframe::egui::{self, Frame, *};
use std::{
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use widgets::*;
use work::{Kind, Photo, Prefs, Task};
use zeroize::Zeroizing;

pub fn open(paths: Vec<PathBuf>, model: Option<String>) -> Result<()> {
    launch(paths, model, false)
}

pub fn launch(paths: Vec<PathBuf>, model: Option<String>, smoke_test: bool) -> Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))?;
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_app_id("io.luxorium.product-images")
            .with_inner_size([1270., 825.])
            .with_min_inner_size([840., 580.])
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc, paths, model);
            if smoke_test {
                app.test_frames = Some(4);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("Cannot open the desktop: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Catalog,
    Review,
    History,
}
#[derive(Debug, Clone, PartialEq)]
enum Dialog {
    Import,
    Standards,
    Model,
    Connect,
    Run,
    Help,
    Inspect(usize),
    Resume,
    Saved(PathBuf),
    Discard,
    Clear,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Filter {
    All,
    Needs,
    Meets,
    Manual,
    Pending,
    Approved,
    Flagged,
    Warnings,
    Failed,
}

struct App {
    test_frames: Option<usize>,
    ctx: Context,
    logo: TextureHandle,
    welcome: TextureHandle,
    thumbs: thumbs::Thumbs,
    prefs: Prefs,
    options: Options,
    model_draft: Options,
    preset_draft: Preset,
    custom_source: String,
    model_kind: usize,
    page: Page,
    dialog: Option<Dialog>,
    detail: Option<usize>,
    retouch: Option<detail::Retouch>,
    zoom: f32,
    pan: Vec2,
    backdrop: usize,
    show_original: bool,
    filter: Filter,
    search: String,
    photos: Vec<Photo>,
    rows: Vec<Entry>,
    folder: Option<PathBuf>,
    manifest: Option<Manifest>,
    store: Option<Store>,
    shop_name: String,
    admin_access: bool,
    group_shared: bool,
    token: Zeroizing<String>,
    auto_sync: bool,
    interval_minutes: u64,
    next_sync: Option<Instant>,
    task: Option<Task>,
    progress: Option<(usize, usize)>,
    message: String,
    error: Option<String>,
    dialog_error: Option<String>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, paths: Vec<PathBuf>, model: Option<String>) -> Self {
        let ctx = cc.egui_ctx.clone();
        setup(&ctx);
        let prefs = Prefs::load();
        let options = Options {
            model: model
                .or_else(|| prefs.source.clone())
                .unwrap_or_else(|| "birefnet".into()),
            keep_alpha: true,
            ..Default::default()
        };
        let mut app = Self {
            test_frames: None,
            logo: embedded(&ctx, "brand", include_bytes!("../assets/icon.png")),
            welcome: embedded(&ctx, "welcome", include_bytes!("../assets/welcome.png")),
            thumbs: thumbs::Thumbs::new(&ctx),
            ctx,
            options,
            model_draft: Options::default(),
            preset_draft: prefs.preset.clone(),
            prefs,
            custom_source: String::new(),
            model_kind: 0,
            page: Page::Catalog,
            dialog: None,
            detail: None,
            retouch: None,
            zoom: 1.,
            pan: Vec2::ZERO,
            backdrop: 0,
            show_original: true,
            filter: Filter::All,
            search: String::new(),
            photos: vec![],
            rows: vec![],
            folder: None,
            manifest: None,
            store: None,
            shop_name: String::new(),
            admin_access: false,
            group_shared: true,
            token: Zeroizing::new(String::new()),
            auto_sync: true,
            interval_minutes: 15,
            next_sync: None,
            task: None,
            progress: None,
            message: "Ready  ·  Photos are processed on this device".into(),
            error: None,
            dialog_error: None,
        };
        if !paths.is_empty() {
            app.scan(paths, false, false);
        }
        app
    }
    fn busy(&self) -> bool {
        self.task.is_some()
    }
    fn selected(&self) -> usize {
        self.photos.iter().filter(|p| p.selected).count()
    }
    fn switch(&mut self, page: Page) {
        self.page = page;
        self.filter = Filter::All;
        self.detail = None;
        self.search.clear();
    }
    fn modal(&mut self, d: Dialog) {
        self.dialog_error = None;
        if d == Dialog::Standards {
            self.preset_draft = self.prefs.preset.clone();
        }
        if d == Dialog::Model {
            self.model_draft = self.options.clone();
            self.model_kind = if self.options.adapter.is_some() {
                5
            } else {
                match self.options.model.as_str() {
                    "birefnet" => 0,
                    "alpha" => 1,
                    "frame" => 2,
                    "modnet" => 3,
                    _ => 4,
                }
            };
            if self.model_kind == 4 {
                self.custom_source = self.options.model.clone();
            }
        }
        self.dialog = Some(d)
    }
    fn open_folder(&mut self, folder: &std::path::Path) {
        if let Err(e) = work::show_folder(folder) {
            self.error = Some(format!("Opening folder: {e:#}"));
        }
    }
    fn rail(&mut self, ctx: &Context) {
        let compact = ctx.content_rect().width() < 1050.;
        let width = if compact { 72. } else { 216. };
        SidePanel::left("rail")
            .exact_width(width)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(PINE)
                    .inner_margin(Margin::symmetric(14, 20)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 5.;
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(vec2(43., 43.)));
                    if !compact {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.;
                            ui.label(title("Luxor", 23.).color(WHITE));
                            ui.label(RichText::new("Product Images").size(14.).color(RAIL_TEXT));
                        });
                    }
                });
                ui.add_space(21.);
                let group = |ui: &mut Ui, text: &str| {
                    if !compact {
                        ui.horizontal(|ui| {
                            ui.add_space(4.);
                            ui.label(
                                title(text, 11.5)
                                    .color(RAIL_LABEL)
                                    .extra_letter_spacing(1.2),
                            );
                        });
                        ui.add_space(2.);
                    }
                };
                group(ui, "WORKSPACE");
                let pending = self.rows.iter().filter(|r| r.mark == Mark::Pending).count();
                for (page, icon, label, count) in [
                    (Page::Catalog, GRID, "Catalog", self.photos.len()),
                    (Page::Review, IMAGES, "Review", pending),
                    (Page::History, HISTORY, "Batches", 0),
                ] {
                    if navigation(ui, icon, label, self.page == page, count, compact).clicked() {
                        self.switch(page);
                    }
                }
                ui.add_space(21.);
                group(ui, "CONFIGURE");
                for (dialog, icon, label) in [
                    (Dialog::Standards, RULES, "Image standards"),
                    (Dialog::Model, AI, "Local models"),
                    (Dialog::Connect, SHOP, "Shopify"),
                ] {
                    let response = ui
                        .add_enabled_ui(!self.busy(), |ui| {
                            navigation(ui, icon, label, false, 0, compact)
                        })
                        .inner;
                    if response.clicked() {
                        self.modal(dialog);
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if !compact {
                        ui.horizontal(|ui| {
                            ui.add_space(4.);
                            ui.label(
                                RichText::new(format!("Version {VERSION}"))
                                    .size(12.5)
                                    .color(RAIL_LABEL),
                            );
                        });
                        ui.add_space(6.);
                    }
                    if navigation(ui, HELP, "Help & shortcuts", false, 0, compact).clicked() {
                        self.modal(Dialog::Help)
                    }
                    if !compact && self.store.is_some() {
                        ui.add_space(4.);
                        ui.horizontal(|ui| {
                            ui.add_space(3.);
                            ui.label(glyph(GOOD, 18., MINT));
                            ui.label(title("Shopify connected", 13.).color(MINT));
                        });
                    }
                });
            });
    }
    fn status(&mut self, ctx: &Context) {
        TopBottomPanel::bottom("status")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(WHITE)
                    .inner_margin(Margin::symmetric(18, 6))
                    .stroke(stroke(1., LINE)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(if self.busy() { 36. } else { 25. });
                    if let Some(task) = &self.task {
                        ui.spinner();
                        if let Some((i, n)) = self.progress
                            && n > 0
                        {
                            ui.add(
                                ProgressBar::new(i as f32 / n as f32)
                                    .desired_width(96.)
                                    .desired_height(8.)
                                    .fill(GREEN),
                            );
                        }
                        if matches!(task.kind, Kind::Scan | Kind::Batch | Kind::Shop) {
                            let paused = task.ctrl.pause.load(Ordering::Relaxed);
                            if tool(
                                ui,
                                if paused { PLAY } else { PAUSE },
                                if paused {
                                    "Continue"
                                } else {
                                    "Pause between files"
                                },
                            )
                            .clicked()
                            {
                                task.ctrl.pause.store(!paused, Ordering::Relaxed);
                            }
                            if tool(ui, STOP, "Stop after current file").clicked() {
                                task.ctrl.cancel();
                                self.message = "Stopping…".into();
                            }
                            if paused {
                                ui.label(title("Paused", 14.).color(WARN));
                            }
                        }
                    } else {
                        ui.label(glyph(LOCK, 17., GREEN));
                    }
                    ui.add(Label::new(muted(&self.message)).truncate())
                        .on_hover_text(&self.message);
                });
            });
    }
    fn main(&mut self, ctx: &Context) {
        self.rail(ctx);
        self.status(ctx);
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(SURFACE)
                    .inner_margin(Margin::symmetric(26, 21)),
            )
            .show(ctx, |ui| match self.page {
                Page::Catalog => self.catalog(ui),
                Page::Review => self.review(ui),
                Page::History => self.history(ui),
            });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if let Some(left) = &mut self.test_frames {
            if *left == 0 {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                *left -= 1;
                ctx.request_repaint();
            }
        }
        self.events();
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(240));
        }
        if !self.busy() && self.dialog.is_none() && self.detail.is_none() && self.error.is_none() {
            let dropped: Vec<_> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect()
            });
            if !dropped.is_empty() {
                self.scan(dropped, true, false);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
                self.modal(Dialog::Import);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter))
                && self.page == Page::Catalog
                && self.selected() > 0
            {
                self.modal(Dialog::Run);
            }
        }
        if let Some(n) = self.detail {
            self.status(ctx);
            self.compare(ctx, n);
        } else {
            self.main(ctx);
        }
        self.dialogs(ctx);
        if self.error.is_some() {
            let modal = Modal::new("operation_error".into())
                .frame(card().inner_margin(24))
                .show(ctx, |ui| {
                    ui.set_width(436.);
                    ui.label(title("Something needs attention", 22.));
                    ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                        ui.label(self.error.as_deref().unwrap_or_default());
                    });
                    if primary(ui, CHECK, "Got it").clicked() {
                        ui.close();
                    }
                });
            if modal.should_close() {
                self.error = None;
            }
        }
        if !self.busy()
            && self.detail.is_none()
            && self.dialog.is_none()
            && ctx.input(|i| !i.raw.hovered_files.is_empty())
        {
            let p = ctx.layer_painter(LayerId::new(Order::Tooltip, "drop".into()));
            p.rect_filled(
                ctx.content_rect(),
                0,
                Color32::from_rgba_unmultiplied(13, 57, 47, 225),
            );
            p.text(
                ctx.content_rect().center(),
                Align2::CENTER_CENTER,
                "Drop photos or folders to check them",
                display(28.),
                WHITE,
            );
        }
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(task) = &self.task {
            task.ctrl.cancel();
        }
    }
}

fn navigation(
    ui: &mut Ui,
    icon: &str,
    text: &str,
    active: bool,
    count: usize,
    compact: bool,
) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
    let p = ui.painter();
    if active || r.hovered() || r.has_focus() {
        p.rect_filled(
            rect,
            9,
            if active {
                ACTIVE
            } else {
                Color32::from_white_alpha(16)
            },
        );
    }
    let color = if active { MINT } else { RAIL_TEXT };
    let xy = pos2(rect.left() + 22., rect.center().y);
    p.text(xy, Align2::CENTER_CENTER, icon, symbols(21.), color);
    if !compact {
        p.text(
            pos2(rect.left() + 43., xy.y),
            Align2::LEFT_CENTER,
            text,
            if active {
                display(15.)
            } else {
                FontId::proportional(15.)
            },
            if active { WHITE } else { color },
        );
        if count > 0 {
            p.text(
                pos2(rect.right() - 11., xy.y),
                Align2::RIGHT_CENTER,
                count.to_string(),
                display(13.),
                MINT,
            );
        }
    }
    if compact { r.on_hover_text(text) } else { r }
}
