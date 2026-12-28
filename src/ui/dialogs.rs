use super::{
    App, Dialog, Page,
    gallery::{State, audit_status, layout_text, model_name},
    widgets::*,
    work::pick_files,
};
use crate::{
    batch, hub,
    model::Device,
    preset::{Anchor, Format, Preset, Size, Upscale},
    shopify::Store,
};
use eframe::egui::{self, Frame, *};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

fn pick(ui: &mut Ui, label: &str, icon: &str, detail: &str) -> bool {
    let width = ui.available_width();
    let (r, response) = ui.allocate_exact_size(vec2(width, 74.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    let p = ui.painter();
    let over = response.hovered() || response.has_focus();
    p.rect_filled(r, 12, if over { SEA } else { SURFACE });
    let c = pos2(r.left() + 30., r.center().y);
    p.text(c, Align2::CENTER_CENTER, icon, symbols(26.), GREEN);
    p.text(
        c + vec2(27., -10.),
        Align2::LEFT_CENTER,
        label,
        display(16.),
        INK,
    );
    p.text(
        c + vec2(27., 12.),
        Align2::LEFT_CENTER,
        detail,
        FontId::proportional(13.5),
        MUTED,
    );
    p.text(
        pos2(r.right() - 22., c.y),
        Align2::CENTER_CENTER,
        NEXT,
        symbols(18.),
        MUTED,
    );
    response.clicked()
}
fn number(ui: &mut Ui, n: &mut u32, max: u32) {
    ui.add(DragValue::new(n).range(1..=max).speed(5).suffix(" px"));
}
fn anchor(ui: &mut Ui, id: &str, v: &mut Anchor, labels: [&str; 3]) {
    let index = match v {
        Anchor::Start => 0,
        Anchor::Center => 1,
        Anchor::End => 2,
    };
    ComboBox::from_id_salt(id)
        .selected_text(labels[index])
        .show_ui(ui, |ui| {
            for (pos, label) in [Anchor::Start, Anchor::Center, Anchor::End]
                .into_iter()
                .zip(labels)
            {
                ui.selectable_value(v, pos, label);
            }
        });
}
fn pair(ui: &mut Ui, label: &str, body: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(132., 32.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(title(label, 14.));
            },
        );
        body(ui);
    });
}
fn action_row(ui: &mut Ui, icon: &str, text: &str, enabled: bool) -> bool {
    ui.add_space(4.);
    ui.separator();
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let ok = ui
            .add_enabled_ui(enabled, |ui| primary(ui, icon, text))
            .inner
            .clicked();
        if flat(ui, "", "Cancel").clicked() {
            ui.close();
        }
        ok
    })
    .inner
}
impl App {
    pub(super) fn dialogs(&mut self, ctx: &Context) {
        let Some(d) = self.dialog.clone() else { return };
        let (icon, name, width) = match &d {
            Dialog::Import => (IMAGES, "Add images", 475.),
            Dialog::Standards => (RULES, "Image standards", 544.),
            Dialog::Model => (AI, "Local models", 560.),
            Dialog::Connect => (SHOP, "Shopify connection", 510.),
            Dialog::Run => (PLAY, "Process selected images", 525.),
            Dialog::Help => (HELP, "Help & shortcuts", 525.),
            Dialog::Inspect(_) => (EYE, "Image details", 495.),
            Dialog::Resume => (PLAY, "Resume this batch", 500.),
            Dialog::Saved(_) => (GOOD, "Approved photos exported", 468.),
            Dialog::Discard => (UNDO, "Discard brush changes?", 426.),
            Dialog::Clear => (TRASH, "Clear local catalog?", 446.),
        };
        let frame = Frame::new()
            .fill(WHITE)
            .corner_radius(18)
            .inner_margin(24)
            .shadow(ctx.style().visuals.window_shadow);
        let id = Id::new(("panel", name));
        let modal=Modal::new(id).frame(frame)
            .area(Modal::default_area(id).default_size(vec2(width+48.,ctx.content_rect().height()-40.)))
            .backdrop_color(Color32::from_rgba_unmultiplied(9,31,30,140)).show(ctx,|ui|{
                ui.set_width(width);
                ui.horizontal(|ui|{
                    ui.label(glyph(icon,25.,GREEN));
                    ui.label(title(name,23.));
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui|{if tool(ui,X,"Close").clicked(){ui.close();}});
                });
                ui.add_space(6.);
                ScrollArea::vertical().id_salt(name).max_height((ctx.content_rect().height()-154.).max(250.)).show(ui,|ui|{
                    ui.set_max_width(width-8.);
                    match &d{
                        Dialog::Import=>{
                            if pick(ui,"Choose images",IMAGES,"PNG, JPEG, WebP, TIFF, BMP and GIF"){
                                if let Some(paths)=pick_files(){self.scan(paths,true,false);}
                            }else if pick(ui,"Open a folder",FOLDER,"Include images in nested folders"){
                                if let Some(path)=rfd::FileDialog::new().pick_folder(){self.scan(vec![path],true,false);}
                            }else if pick(ui,"Sync a Shopify store",SHOP,"Check product listings in read-only mode"){self.modal(Dialog::Connect);}
                            if flat(ui,BOX,"Open the sample catalog").clicked(){self.scan(vec![],false,true);}
                        }
                        Dialog::Standards=>self.standard_form(ui),
                        Dialog::Model=>self.model_form(ui),
                        Dialog::Connect=>self.store_form(ui),
                        Dialog::Run=>self.run_form(ui),
                        Dialog::Help=>self.help(ui),
                        Dialog::Inspect(n)=>self.inspect(ui,*n),
                        Dialog::Resume=>{
                            ui.label("Luxor checks the original files, model and completed images before retrying missing or failed results. It keeps existing approvals.");
                            if let Some(m)=&self.manifest{
                                ui.label(title(&m.model.name,16.));
                                ui.label(muted(&m.options.model));
                                if m.options.adapter.is_some(){inline_error(ui,"Use the CLI to explicitly select the same trusted adapter and resume.");}
                                else{
                                    blurb(ui,LOCK,"Only resume your own jobs. The model specified in this folder may be loaded from disk or Hugging Face.");
                                    if action_row(ui,PLAY,"Verify & resume",true){self.run(true);}
                                }
                            }
                        }
                        Dialog::Saved(dir)=>{
                            ui.label("A separate copy of each approved image and its listing reference is ready. Your Shopify listings are unchanged.");
                            ui.label(muted(dir.display().to_string()));
                            if primary(ui,FOLDER,"Show export folder").clicked(){self.open_folder(dir);ui.close();}
                        }
                        Dialog::Discard=>{
                            ui.label("The saved cutout and original photo will stay unchanged.");
                            if action_row(ui,UNDO,"Discard changes",true){self.retouch=None;self.zoom=1.;self.pan=Vec2::ZERO;ui.close();}
                        }
                        Dialog::Clear=>{
                            ui.label("This removes the photos from the catalog view. Your originals, results and batch history stay on disk.");
                            if action_row(ui,TRASH,"Clear catalog",true){
                                self.photos.clear();self.switch(Page::Catalog);self.message="Local catalog cleared".into();ui.close();
                            }
                        }
                    }
                    if let Some(e)=&self.dialog_error{inline_error(ui,e);}
                });
            });
        if modal.should_close() && self.dialog.as_ref() == Some(&d) {
            self.dialog = None;
        }
        if self.dialog != Some(Dialog::Connect) {
            self.token = Zeroizing::new(String::new());
        }
    }
    fn standard_form(&mut self, ui: &mut Ui) {
        let p = &mut self.preset_draft;
        ui.label(muted(
            "These settings control catalog checks and future exports.",
        ));
        ui.horizontal_wrapped(|ui| {
            if button(ui, FOLDER, "Load preset").clicked()
                && let Some(file) = rfd::FileDialog::new()
                    .add_filter("Image standards", &["json"])
                    .pick_file()
            {
                match Preset::load(&file) {
                    Ok(config) => {
                        *p = config;
                        self.dialog_error = None
                    }
                    Err(e) => self.dialog_error = Some(format!("{e:#}")),
                }
            }
            if button(ui, SAVE, "Save as…").clicked() {
                if let Err(e) = p.bounds() {
                    self.dialog_error = Some(e.to_string());
                } else if let Some(file) = rfd::FileDialog::new()
                    .set_file_name("image-standards.json")
                    .save_file()
                {
                    self.dialog_error =
                        batch::write_new(&file, |w| Ok(serde_json::to_writer_pretty(w, p)?))
                            .err()
                            .map(|e| e.to_string());
                    if self.dialog_error.is_none() {
                        self.message = "Saved image standards".into();
                    }
                }
            }
            if flat(ui, UNDO, "Reset defaults").clicked() {
                *p = Preset::default();
                self.dialog_error = None;
            }
        });
        section(ui, "Layout");
        pair(ui, "Canvas", |ui| {
            number(ui, &mut p.canvas[0], 16384);
            ui.label("×");
            number(ui, &mut p.canvas[1], 16384);
        });
        pair(ui, "Subject size", |ui| {
            let mut mode = match p.subject {
                Size::Longest(_) => 0,
                Size::Percent(_) => 1,
                Size::Fit(_) => 2,
            };
            let previous = mode;
            ComboBox::from_id_salt("size_type")
                .selected_text(["Longest side", "Fill", "Fit inside"][mode])
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut mode, 0, "Longest side");
                    ui.selectable_value(&mut mode, 1, "Fill");
                    ui.selectable_value(&mut mode, 2, "Fit inside");
                });
            if mode != previous {
                p.subject = match mode {
                    0 => Size::Longest(p.canvas[0].min(p.canvas[1]) * 85 / 100),
                    1 => Size::Percent(85),
                    _ => Size::Fit(p.canvas),
                };
            }
            match &mut p.subject {
                Size::Longest(n) => number(ui, n, 16384),
                Size::Percent(n) => {
                    ui.add(DragValue::new(n).range(1..=100).suffix("%"));
                }
                Size::Fit([w, h]) => {
                    number(ui, w, 16384);
                    ui.label("×");
                    number(ui, h, 16384);
                }
            }
        });
        pair(ui, "Alignment", |ui| {
            anchor(
                ui,
                "horizontal",
                &mut p.horizontal,
                ["Left", "Center", "Right"],
            );
            anchor(ui, "vertical", &mut p.vertical, ["Top", "Middle", "Bottom"]);
        });
        pair(ui, "Min. margin", |ui| {
            ui.add(DragValue::new(&mut p.margin).range(0..=8192).suffix(" px"));
        });
        section(ui, "Output");
        pair(ui, "Format", |ui| {
            for (v, l) in [
                (Format::Png, "PNG"),
                (Format::Webp, "WebP"),
                (Format::Jpeg, "JPEG"),
            ] {
                if ui.selectable_value(&mut p.format, v, l).changed()
                    && p.format == Format::Jpeg
                    && p.background.is_none()
                {
                    p.background = Some([255; 3]);
                }
            }
            if p.format == Format::Jpeg {
                ui.add(
                    DragValue::new(&mut p.quality)
                        .prefix("Quality ")
                        .range(1..=100),
                );
            }
        });
        pair(ui, "Background", |ui| {
            let mut solid = p.background.is_some();
            ui.add_enabled_ui(p.format != Format::Jpeg, |ui| {
                ui.selectable_value(&mut solid, false, "Transparent");
            });
            ui.selectable_value(&mut solid, true, "Solid");
            if solid {
                let c = p.background.get_or_insert([255; 3]);
                ui.color_edit_button_srgb(c);
                ui.label(muted(format!("#{}", hex::encode_upper(c))));
            } else {
                p.background = None;
            }
        });
        pair(ui, "Small subjects", |ui| {
            let label = match p.upscale {
                Upscale::Warn => "Enlarge & warn",
                Upscale::Never => "Keep native size",
                Upscale::Always => "Always enlarge",
                Upscale::Hold => "Hold for review",
            };
            ComboBox::from_id_salt("upscale")
                .width(160.)
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut p.upscale, Upscale::Warn, "Enlarge & warn");
                    ui.selectable_value(&mut p.upscale, Upscale::Never, "Keep native size");
                    ui.selectable_value(&mut p.upscale, Upscale::Hold, "Hold for review");
                    ui.selectable_value(&mut p.upscale, Upscale::Always, "Always enlarge");
                });
            if matches!(p.upscale, Upscale::Warn | Upscale::Hold) {
                ui.label("above");
                ui.add(
                    DragValue::new(&mut p.limit_percent)
                        .range(0..=10000)
                        .suffix("%"),
                );
            }
        });
        ui.label(muted("Rust trims transparent edges, keeps product groups together and scales them proportionally."));
        let ok = p.bounds();
        if let Err(e) = &ok {
            inline_error(ui, &e.to_string());
        }
        if action_row(ui, CHECK, "Apply standards", ok.is_ok()) {
            self.change_preset(self.preset_draft.clone());
        }
    }
    fn model_form(&mut self, ui: &mut Ui) {
        ui.label(muted(
            "Choose how to isolate the subject. Normalization always runs in Rust.",
        ));
        let options = [
            ("BiRefNet Lite", "General product cutouts  ·  214 MiB"),
            (
                "Existing transparency",
                "Skip inference for prepared cutouts",
            ),
            ("Keep background", "Resize the whole photo"),
            ("MODNet", "Portrait matting  ·  25 MiB"),
            ("Your model", "ONNX file, model.json or Hugging Face"),
            ("Local adapter", "Run a trusted executable"),
        ];
        for (i, (name, description)) in options.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(203., 29.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if ui
                            .add(egui::RadioButton::new(
                                self.model_kind == i,
                                title(*name, 14.5),
                            ))
                            .clicked()
                        {
                            self.model_kind = i;
                        }
                    },
                );
                ui.label(muted(*description));
            });
        }
        let o = &mut self.model_draft;
        if self.model_kind != 5 {
            o.adapter = None;
        }
        o.model = match self.model_kind {
            0 => "birefnet",
            1 => "alpha",
            2 => "frame",
            3 => "modnet",
            _ => "",
        }
        .into();
        let mut valid = true;
        if self.model_kind == 4 {
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.custom_source)
                        .desired_width(375.)
                        .hint_text("hf://owner/repo@revision/path.onnx"),
                );
                if button(ui, FOLDER, "Browse").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("ONNX model or descriptor", &["json", "onnx"])
                        .pick_file()
                {
                    self.custom_source = path.to_string_lossy().into_owned();
                }
            });
            o.model = self.custom_source.trim().to_string();
            valid = hub::Reference::parse(&o.model).is_ok()
                || Path::new(&o.model).is_file()
                || Path::new(&o.model).join("model.json").is_file();
            if !valid {
                ui.label(muted(
                    "Select a local model or paste a public Hugging Face ONNX file URL.",
                ));
            }
            ui.hyperlink_to(
                "Model settings and supported formats",
                "https://github.com/Luxorium/product-images/blob/main/docs/models.md",
            );
        } else if self.model_kind == 5 {
            ui.horizontal(|ui| {
                if button(ui, FOLDER, "Choose program").clicked()
                    && let Some(file) = rfd::FileDialog::new().pick_file()
                {
                    o.adapter = Some(file);
                }
                ui.add(
                    Label::new(muted(
                        o.adapter
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                    ))
                    .truncate(),
                );
            });
            valid = o.adapter.as_ref().is_some_and(|p| p.is_file());
            blurb(
                ui,
                WARNING,
                "This program runs with your permissions. Only choose an adapter you trust. It receives input.png and mask.png paths.",
            );
        } else if matches!(self.model_kind, 0 | 3) {
            let (name, link) = if self.model_kind == 0 {
                (
                    "BiRefNet Lite on Hugging Face · MIT",
                    "https://huggingface.co/onnx-community/BiRefNet_lite-ONNX",
                )
            } else {
                (
                    "MODNet on Hugging Face · Apache-2.0",
                    "https://huggingface.co/Xenova/modnet",
                )
            };
            ui.hyperlink_to(name, link);
        }
        if matches!(self.model_kind, 0 | 3 | 4) {
            ui.separator();
            pair(ui, "Run on", |ui| {
                ComboBox::from_id_salt("device")
                    .selected_text(match o.device {
                        Device::Cpu => "CPU",
                        Device::Cuda => "CUDA",
                        Device::Vitis => "Ryzen AI",
                        Device::Coreml => "Core ML",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut o.device, Device::Cpu, "CPU");
                        if cfg!(target_os = "macos") {
                            ui.selectable_value(&mut o.device, Device::Coreml, "Core ML");
                        } else {
                            ui.selectable_value(&mut o.device, Device::Cuda, "NVIDIA CUDA");
                        }
                        if cfg!(windows) {
                            ui.selectable_value(&mut o.device, Device::Vitis, "Ryzen AI (Vitis)");
                        }
                    });
                ui.add(
                    DragValue::new(&mut o.threads)
                        .range(1..=64)
                        .suffix(" CPU threads"),
                );
            });
            if o.device != Device::Cpu {
                ui.label(muted("Advanced: supply a compatible ONNX Runtime build and device drivers. Some operators may still use the CPU."));
            }
            ui.checkbox(
                &mut o.keep_alpha,
                "Skip the model for photos with fully transparent pixels",
            );
            blurb(
                ui,
                LOCK,
                "Hub weights are downloaded on first use and verified locally. Only use models you trust. Built-in inference keeps your photos on this computer.",
            );
        } else {
            o.device = Device::Cpu;
            o.keep_alpha = false;
        }
        if action_row(ui, CHECK, "Use these settings", valid) {
            self.choose_model();
        }
    }
    fn store_form(&mut self, ui: &mut Ui) {
        if let Some(store) = self.store.clone() {
            ui.label(title(store.domain(), 17.));
            ui.label(muted(format!(
                "{} images  ·  {}  ·  Read-only",
                self.photos.len(),
                if store.admin() {
                    "Admin catalog"
                } else {
                    "Published products"
                }
            )));
            if self.next_sync.is_none() {
                ui.label(
                    RichText::new("Sync paused. Retry or reconnect with a fresh token.")
                        .color(WARN),
                );
            }
        } else {
            ui.label("Sync listing images for a local review. Luxor never changes your store.");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.admin_access, false, "Published products");
                ui.selectable_value(&mut self.admin_access, true, "Admin catalog");
            });
            section(ui, "Store domain");
            ui.add(
                TextEdit::singleline(&mut self.shop_name)
                    .desired_width(f32::INFINITY)
                    .hint_text("your-shop.myshopify.com"),
            );
            if self.admin_access {
                section(ui, "Admin API access token");
                ui.add(
                    TextEdit::singleline(&mut *self.token)
                        .password(true)
                        .desired_width(f32::INFINITY)
                        .hint_text("Access token with read_products"),
                );
                blurb(
                    ui,
                    LOCK,
                    "Use an access token, never your password or client secret. The token stays in memory for this session. Photos are cached locally.",
                );
            } else {
                self.token = Zeroizing::new(String::new());
                blurb(
                    ui,
                    LOCK,
                    "No login needed for public products. Only photos available through the Storefront API will be downloaded and cached locally.",
                );
                if flat(ui, SHOP, "Use Shopify’s demo store").clicked() {
                    self.shop_name = "mock.shop".into();
                }
            }
            ui.hyperlink_to(
                "How to connect a store",
                "https://github.com/Luxorium/product-images/blob/main/docs/shopify.md",
            );
        }
        let old = (self.auto_sync, self.interval_minutes);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.auto_sync, "Auto-sync while Luxor is open");
            ui.add_enabled_ui(self.auto_sync, |ui| {
                ui.add(
                    DragValue::new(&mut self.interval_minutes)
                        .range(5..=1440)
                        .prefix("Every ")
                        .suffix(" min"),
                );
            });
        });
        if old != (self.auto_sync, self.interval_minutes) && self.store.is_some() {
            self.next_sync = Some(Instant::now() + Duration::from_secs(60 * self.interval_minutes));
        }
        if let Some(store) = self.store.clone() {
            ui.horizontal(|ui| {
                if primary(ui, SYNC, "Sync now").clicked() {
                    self.sync(store);
                }
                if button(ui, X, "Disconnect").clicked() {
                    self.store = None;
                    self.photos.clear();
                    self.next_sync = None;
                    self.shop_name.clear();
                    self.dialog = None;
                    self.switch(Page::Catalog);
                    self.message =
                        "Store disconnected. Local copies remain in the app data folder.".into();
                }
            });
        } else {
            if !self.photos.is_empty() {
                ui.label(muted("Connecting replaces the current catalog view. Files and batches stay unchanged."));
            }
            let enabled = !self.shop_name.trim().is_empty()
                && (!self.admin_access || !self.token.trim().is_empty());
            if action_row(ui, SHOP, "Connect & sync", enabled) {
                let token = std::mem::take(&mut *self.token);
                let result = if self.admin_access {
                    Store::new(&self.shop_name, token)
                } else {
                    Store::published(&self.shop_name)
                };
                match result {
                    Ok(store) => self.sync(store),
                    Err(e) => self.dialog_error = Some(e.to_string()),
                }
            }
        }
    }
    fn run_form(&mut self, ui: &mut Ui) {
        let opts = self.options_for_selection();
        let n = self.selected();
        ui.label(title(
            format!("{n} selected  ·  {}", model_name(&opts)),
            17.,
        ));
        ui.label(muted(layout_text(&self.prefs.preset)));
        if self.store.is_some() {
            let unique = self
                .photos
                .iter()
                .filter(|p| p.selected && p.eligible())
                .filter_map(|p| p.input.as_ref().map(|i| &i.path))
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            if unique < n {
                ui.checkbox(
                    &mut self.group_shared,
                    format!("Process shared images once  ·  {unique} unique photos"),
                );
                ui.label(muted(
                    "The approved export keeps the links to all selected listings.",
                ));
            }
        }
        if self.options.model != opts.model && opts.model == "alpha" {
            blurb(
                ui,
                GOOD,
                "Every selected image has transparent padding. This batch can skip the model.",
            );
        } else if opts.model == "birefnet" || opts.model == "modnet" {
            blurb(
                ui,
                AI,
                if opts.model == "birefnet" {
                    "BiRefNet Lite runs locally. First use downloads 214 MiB of model weights from Hugging Face."
                } else {
                    "MODNet runs locally. First use downloads 25 MiB of model weights from Hugging Face."
                },
            );
        } else if let Some(program) = opts.adapter.as_ref() {
            blurb(
                ui,
                WARNING,
                &format!(
                    "This will run your trusted local adapter: {}",
                    program.display()
                ),
            );
        } else if opts.model == "alpha"
            && self
                .photos
                .iter()
                .any(|r| r.selected && r.inspection.as_ref().is_some_and(|s| !s.transparency))
        {
            blurb(
                ui,
                WARNING,
                "Some photos are opaque. Select a background removal model to process those images.",
            );
        }
        section(ui, "Save a new batch in");
        ui.horizontal(|ui| {
            if button(ui, FOLDER, "Choose folder").clicked()
                && let Some(dir) = rfd::FileDialog::new().pick_folder()
            {
                self.prefs.folder = dir;
                self.save_prefs();
            }
            ui.add(Label::new(muted(self.prefs.folder.display().to_string())).truncate())
                .on_hover_text(self.prefs.folder.display().to_string());
        });
        ui.label(muted("Each batch includes full-resolution cutouts, normalized exports and a report. Existing files and live listings are never replaced."));
        ui.horizontal(|ui| {
            if flat(ui, AI, "Change model").clicked() {
                self.modal(Dialog::Model);
            }
            if flat(ui, RULES, "Edit standards").clicked() {
                self.modal(Dialog::Standards);
            }
        });
        if action_row(ui, PLAY, "Start processing", n > 0) {
            self.run(false);
        }
    }
    fn inspect(&mut self, ui: &mut Ui, n: usize) {
        let Some(photo) = self.photos.get_mut(n) else {
            ui.close();
            return;
        };
        let State(icon, label, fg, bg) = audit_status(photo);
        ui.label(title(photo.title(), 17.));
        ui.horizontal(|ui| {
            badge(ui, icon, label, fg, bg);
            if let Some(info) = &photo.inspection {
                ui.label(muted(format!(
                    "{} × {}  ·  {}",
                    info.dimensions[0],
                    info.dimensions[1],
                    info.format.to_uppercase()
                )));
            }
        });
        if let Some(input) = &photo.input {
            let h = (ui.ctx().content_rect().height() * 0.39).clamp(190., 355.);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            checker(ui.painter(), rect, 14.);
            if let Some(tex) = self.thumbs.get(&input.path, true) {
                paint_texture(ui.painter(), &tex, fit(rect, tex.size_vec2()));
            }
            if let Some([l, t, r, b]) = photo.inspection.as_ref().and_then(|i| i.bounds) {
                ui.label(muted(format!("Visible area  ·  {} × {} px", r - l, b - t)));
            }
        }
        if photo.audit.reasons.is_empty() {
            ui.label("All measurable standards match. Check product edges visually.");
        }
        for why in &photo.audit.reasons {
            ui.label(why);
        }
        if let Some((listing, store)) = photo.listing.as_ref().zip(self.store.as_ref())
            && store.domain() != "mock.shop"
        {
            ui.hyperlink_to("Open product in Shopify", listing.admin_url(store));
        }
        if photo.eligible()
            && action_row(
                ui,
                CHECK,
                if photo.selected {
                    "Deselect"
                } else {
                    "Select for processing"
                },
                true,
            )
        {
            photo.selected = !photo.selected;
            ui.close();
        }
    }
    fn help(&mut self, ui: &mut Ui) {
        for (head, body) in [
            (
                "1   Add product photos",
                "Use Ctrl / Cmd + O, drop a folder, or connect a Shopify store. The eye on each catalog card explains its status.",
            ),
            (
                "2   Choose a standard and model",
                "Set canvas, subject size and placement. Use a local model to remove backgrounds or use the existing transparency.",
            ),
            (
                "3   Process and review",
                "Select photos and press Ctrl / Cmd + Enter. Open a result and use ← / → to compare photos, A to approve and F to flag. Corrections create a new revision.",
            ),
            (
                "4   Export approved images",
                "Copy your approved set to a separate folder. No changes are written to Shopify. Use Batches to return to previous work.",
            ),
        ] {
            section(ui, head);
            ui.label(body);
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(glyph(GITHUB, 19., INK));
            ui.hyperlink_to(
                "Source & documentation",
                "https://github.com/Luxorium/product-images",
            );
            ui.hyperlink_to(
                "Report an issue",
                "https://github.com/Luxorium/product-images/issues",
            );
        });
        if flat(ui, FOLDER, "Show local app data").clicked() {
            match crate::app_data().and_then(|dir| {
                std::fs::create_dir_all(&dir)?;
                Ok(dir)
            }) {
                Ok(dir) => self.open_folder(&dir),
                Err(e) => self.dialog_error = Some(e.to_string()),
            }
        }
        ui.label(muted("Luxor Product Images · MIT licensed. Models, runtime and fonts have their own licenses."));
    }
}
