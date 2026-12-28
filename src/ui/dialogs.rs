use super::{
    App, Dialog, GalleryScope, Page,
    changes::Changes,
    gallery::{State, audit_status, layout_text},
    widgets::*,
    work::pick_files,
};
use crate::{
    batch, hub,
    model::Device,
    preset::{Anchor, Preset, Size, Upscale},
    review::Mark,
    shopify::Store,
};
use eframe::egui::{self, Frame, *};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ModelChoice {
    BuiltIn(&'static str),
    Custom,
    Adapter,
}

impl ModelChoice {
    fn is_onnx(self) -> bool {
        !matches!(self, Self::Adapter | Self::BuiltIn("alpha" | "frame"))
    }

    const CHOICES: &[(Self, &'static str, &'static str)] = &[
        (
            Self::BuiltIn("birefnet-512"),
            "BiRefNet Lite 512",
            "Everyday cutouts  ·  183 MiB",
        ),
        (
            Self::BuiltIn("birefnet"),
            "BiRefNet Lite 1024",
            "Fine detail  ·  214 MiB  ·  High memory",
        ),
        (
            Self::BuiltIn("alpha"),
            "Existing transparency",
            "Skip inference for prepared cutouts",
        ),
        (
            Self::BuiltIn("frame"),
            "Keep background",
            "Resize the whole photo",
        ),
        (
            Self::BuiltIn("modnet"),
            "MODNet",
            "Portrait matting  ·  25 MiB",
        ),
        (
            Self::Custom,
            "Your model",
            "ONNX file, model.json or Hugging Face",
        ),
        (Self::Adapter, "Local adapter", "Run a trusted executable"),
    ];

    pub(super) fn for_options(options: &crate::model::Options) -> Self {
        if options.adapter.is_some() {
            return Self::Adapter;
        }
        Self::CHOICES
            .iter()
            .find_map(|&(choice, _, _)| {
                matches!(choice, Self::BuiltIn(id) if id == options.model).then_some(choice)
            })
            .unwrap_or(Self::Custom)
    }
}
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

fn token_field(ui: &mut Ui, token: &mut String) {
    // A masked text field still collects undo states. Don't leave credentials
    // recoverable by Ctrl+Z after cancellation, disconnect or switching stores.
    let mut input = TextEdit::singleline(token)
        .id_salt("shopify-admin-access")
        .password(true)
        .desired_width(f32::INFINITY)
        .hint_text("Access token with read_products")
        .show(ui);
    input.state.clear_undoer();
    input.state.store(ui.ctx(), input.response.id);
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
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 42.),
        Layout::right_to_left(Align::Center),
        |ui| {
            let ok = ui
                .add_enabled_ui(enabled, |ui| primary(ui, icon, text))
                .inner
                .clicked();
            if flat(ui, "", "Cancel").clicked() {
                ui.close();
            }
            ok
        },
    )
    .inner
}
impl App {
    pub(super) fn dialogs(&mut self, ctx: &Context) {
        let Some(d) = self.dialog.clone() else { return };
        let (icon, name, width) = match &d {
            Dialog::Import => (IMAGES, "Add images", 475.),
            Dialog::ReplaceCatalog(_, _) => (IMAGES, "Switch to local photos?", 468.),
            Dialog::Standards => (RULES, "Image standards", 608.),
            Dialog::Reuse => (STACK, "Reuse cutouts", 608.),
            Dialog::Recolor(_) => (CHECKER, "Change background", 608.),
            Dialog::Reprocess => (SYNC, "Run again from inputs", 608.),
            Dialog::Label(_) => (EDIT, "Name this batch", 460.),
            Dialog::Group(Mark::Approved) => (CHECK, "Approve selected results?", 485.),
            Dialog::Group(_) => (FLAG, "Flag selected results?", 485.),
            Dialog::Model => (AI, "Local models", 560.),
            Dialog::Connect => (SHOP, "Shopify connection", 510.),
            Dialog::Run => (PLAY, "Process selected images", 608.),
            Dialog::Help => (HELP, "Help & shortcuts", 525.),
            Dialog::Inspect(_) => (EYE, "Image details", 495.),
            Dialog::Listings(_) => (SHOP, "Shopify listings", 560.),
            Dialog::Resume => (PLAY, "Resume this batch", 500.),
            Dialog::CheckListings(_) => (SHOP, "Check listings before export", 540.),
            Dialog::Saved(_) => (GOOD, "Approved photos exported", 468.),
            Dialog::Discard => (UNDO, "Discard mask changes?", 426.),
            Dialog::Exit => (WARNING, "Close Luxor?", 457.),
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
                // The previous height of this modal can be much smaller than
                // its new content, for example after disconnecting Shopify.
                // Keep the actions in reach when adding a token, opening an
                // advanced model, or using a short laptop display.
                let reserve = match d {
                    Dialog::Connect if self.store.is_none() && !self.photos.is_empty() => 124.,
                    Dialog::Connect | Dialog::Model | Dialog::Standards | Dialog::Reuse | Dialog::Recolor(_)
                    | Dialog::Run | Dialog::Reprocess | Dialog::CheckListings(_) => 76.,
                    _ => 0.,
                };
                let max_height = (ctx.content_rect().height()-154.-reserve).max(190.);
                let mut model_valid = false;
                ScrollArea::vertical().id_salt(name).min_scrolled_height(max_height).max_height(max_height).show(ui,|ui|{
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
                        Dialog::ReplaceCatalog(paths, demo)=>{
                            ui.label("This replaces the current catalog view and clears its selections. Your files and batches stay on disk.");
                            if let Some(store) = &self.store {
                                ui.label(if store.admin() {
                                    "The Admin session will end. You’ll need a token to reconnect."
                                } else if self.prefs.public_store.as_deref() == Some(store.domain()) {
                                    "Shopify sync will stop for this session. Your startup connection stays enabled."
                                } else {
                                    "Shopify sync will stop. You can reconnect at any time."
                                });
                            }
                            if action_row(ui, IMAGES, if *demo {"Open sample catalog"} else {"Switch to local photos"}, true) {
                                self.scan_local(paths.as_ref().clone(), false, *demo);
                            }
                        }
                        Dialog::Standards|Dialog::Reuse=>self.standard_form(ui),
                        Dialog::Recolor(_)=>{
                            self.background_form(ui);
                            ui.label(title(layout_text(&self.preset_draft), 15.));
                            ui.label("Make a separate batch for this photo using the latest saved cutout. The original batch and its approvals stay unchanged.");
                            ui.add(Label::new(muted(self.prefs.folder.display().to_string())).truncate())
                                .on_hover_text(self.prefs.folder.display().to_string());
                        }
                        Dialog::Model=>model_valid=self.model_form(ui),
                        Dialog::Connect=>self.store_form(ui),
                        Dialog::Run=>self.run_form(ui),
                        Dialog::Reprocess=>self.reprocess_form(ui),
                        Dialog::Label(path)=>{
                            ui.label("This name appears in Batches. Files and folders stay in place.");
                            ui.add(TextEdit::singleline(&mut self.batch_label).desired_width(f32::INFINITY)
                                .char_limit(90).hint_text(super::work::history_title(path)));
                            ui.label(muted("Clear the name to show the original date or folder name."));
                            if action_row(ui,SAVE,"Save name",true){
                                self.prefs.batches.entry(path.clone()).or_default().label=self.batch_label.trim().to_owned();
                                self.save_prefs();
                                ui.close();
                            }
                        }
                        Dialog::Group(mark)=>self.group_form(ui,*mark),
                        Dialog::Help=>self.help(ui),
                        Dialog::Inspect(n)=>self.inspect(ui,*n),
                        Dialog::Listings(n)=>self.listings(ui,*n),
                        Dialog::CheckListings(report)=>self.listing_conflicts(ui,report),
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
                        Dialog::Exit=>self.exit_form(ui),
                        Dialog::Clear=>{
                            ui.label("This removes the photos from the catalog view. Your originals, results and batch history stay on disk.");
                            if action_row(ui,TRASH,"Clear catalog",true){
                                self.photos.clear();self.switch(Page::Catalog);self.message="Local catalog cleared".into();ui.close();
                            }
                        }
                    }
                    if let Some(e)=&self.dialog_error{inline_error(ui,e);}
                });
                if self.dialog.as_ref()==Some(&d) {
                    match d {
                        Dialog::Connect=>self.store_actions(ui),
                        Dialog::Standards|Dialog::Reuse|Dialog::Recolor(_)|Dialog::Run|Dialog::Reprocess=>self.standard_actions(ui),
                        Dialog::Model=>self.model_actions(ui,model_valid),
                        Dialog::CheckListings(_) if action_row(ui, EXPORT, "Export saved copies", true) => self.pick_export_folder(),
                        _=>{}
                    }
                }
            });
        if modal.should_close() && self.dialog.as_ref() == Some(&d) {
            self.dialog = None;
            if d == Dialog::Exit {
                self.exit_after_work = false;
            }
        }
        if self.dialog != Some(Dialog::Connect) {
            self.token = Zeroizing::new(String::new());
        }
        if let Some(task) = &self.task
            && task.kind == super::Kind::Preview
            && !matches!(
                self.dialog,
                Some(Dialog::Run | Dialog::Reprocess | Dialog::Exit)
            )
        {
            task.ctrl.cancel();
        }
    }
    fn exit_form(&mut self, ui: &mut Ui) {
        if self.exit_after_work {
            ui.label("Waiting for the current operation to finish safely…");
            if button(ui, BACK, "Keep window open").clicked() {
                ui.close();
            }
            return;
        }
        let (explanation, action) = if let Some(task) = &self.task {
            if task.kind == super::Kind::Batch {
                (
                    "Stop processing after the current photo? Completed results stay in Batches.",
                    "Stop & close",
                )
            } else if task.kind == super::Kind::Export {
                (
                    "Stop this export and discard the unfinished copy? Your approvals stay saved.",
                    "Stop & close",
                )
            } else if task.kind.can_stop() {
                (
                    "Stop the current operation and close the window?",
                    "Stop & close",
                )
            } else {
                (
                    "Luxor will wait for the current operation to finish before closing.",
                    "Finish & close",
                )
            }
        } else if self
            .retouch
            .as_ref()
            .is_some_and(super::detail::Retouch::unsaved)
        {
            (
                "Closing now discards the current mask changes. Cancel to keep editing or save a revision.",
                "Discard & close",
            )
        } else {
            ("Your operation has finished.", "Close")
        };
        ui.label(explanation);
        if action_row(ui, X, action, true) {
            if let Some(t) = &self.task
                && t.kind.can_stop()
            {
                t.ctrl.cancel();
            }
            self.exit_after_work = true;
            ui.ctx().request_repaint();
        }
    }
    fn standard_form(&mut self, ui: &mut Ui) {
        let reuse = self.dialog == Some(Dialog::Reuse);
        if reuse {
            let count = self
                .review_indices()
                .into_iter()
                .filter(|&i| self.rows[i].item.error.is_none())
                .count();
            ui.label(title(format!("Visible cutouts: {count}"), 16.));
            ui.label(muted(
                "Use the latest corrections and saved layout in a new batch. No model needed.",
            ));
            ui.add(Label::new(muted(self.prefs.folder.display().to_string())).truncate())
                .on_hover_text(self.prefs.folder.display().to_string());
        } else {
            ui.label(muted(
                "These settings control catalog checks and future exports.",
            ));
        }
        self.background_form(ui);
        let p = &mut self.preset_draft;
        ui.horizontal_wrapped(|ui| {
            if button(ui, FOLDER, "Load preset").clicked()
                && let Some(file) = rfd::FileDialog::new()
                    .add_filter("Image standards", &["json"])
                    .pick_file()
            {
                match Preset::load(&file) {
                    Ok(config) => {
                        *p = config;
                        self.background.reset_colors(p, &self.prefs.recent_colors);
                        self.dialog_error = None
                    }
                    Err(e) => self.dialog_error = Some(format!("{e:#}")),
                }
            }
            if ui
                .add_enabled_ui(self.background.valid(), |ui| button(ui, SAVE, "Save as…"))
                .inner
                .clicked()
            {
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
                self.background.reset_colors(p, &self.prefs.recent_colors);
                self.dialog_error = None;
            }
            if reuse && flat(ui, RULES, "My standards").clicked() {
                *p = self.prefs.preset.clone();
                self.background.reset_colors(p, &self.prefs.recent_colors);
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
        if let Err(e) = p.bounds() {
            inline_error(ui, &e.to_string());
        }
    }
    fn standard_actions(&mut self, ui: &mut Ui) {
        let valid = !self.busy() && self.preset_draft.bounds().is_ok() && self.background.valid();
        let (icon, text) = match self.dialog {
            Some(Dialog::Run) => (PLAY, "Start processing"),
            Some(Dialog::Reprocess) => (PLAY, "Create new batch"),
            Some(Dialog::Reuse) => (STACK, "Create new batch"),
            Some(Dialog::Recolor(_)) => (STACK, "Create new version"),
            _ => (CHECK, "Apply standards"),
        };
        if !action_row(ui, icon, text, valid) {
            return;
        }
        match self.dialog {
            Some(Dialog::Run) if self.selected() > 0 => self.run(false),
            Some(Dialog::Reprocess) if !self.review_indices().is_empty() => self.reprocess(),
            Some(Dialog::Reuse | Dialog::Recolor(_)) => self.reuse(),
            Some(Dialog::Standards) => self.change_preset(self.preset_draft.clone()),
            _ => {}
        }
    }
    fn model_form(&mut self, ui: &mut Ui) -> bool {
        ui.label(muted(
            "Choose how to isolate the subject. Normalization always runs in Rust.",
        ));
        for &(choice, name, description) in ModelChoice::CHOICES {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(203., 29.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if ui
                            .add(egui::RadioButton::new(
                                self.model_kind == choice,
                                title(name, 14.5),
                            ))
                            .clicked()
                        {
                            self.model_kind = choice;
                        }
                    },
                );
                ui.label(muted(description));
            });
        }
        let o = &mut self.model_draft;
        if self.model_kind != ModelChoice::Adapter {
            o.adapter = None;
        }
        o.model = match self.model_kind {
            ModelChoice::BuiltIn(key) => key,
            _ => "",
        }
        .into();
        let mut valid = true;
        if self.model_kind == ModelChoice::Custom {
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
        } else if self.model_kind == ModelChoice::Adapter {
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
        } else {
            match o.model.as_str() {
                "birefnet-512" => {
                    ui.hyperlink_to(
                        "BiRefNet Lite 512 on Hugging Face · MIT",
                        "https://huggingface.co/studioludens/birefnet-lite-512",
                    );
                    ui.label(muted("About 2 GiB of memory in CPU tests. Check fine edges and glass at full size."));
                }
                "birefnet" => {
                    ui.hyperlink_to(
                        "BiRefNet Lite on Hugging Face · MIT",
                        "https://huggingface.co/onnx-community/BiRefNet_lite-ONNX",
                    );
                    ui.colored_label(
                        WARN,
                        "Allow at least 8 GiB of free memory. Choose 512 for smaller computers.",
                    );
                }
                "modnet" => {
                    ui.hyperlink_to(
                        "MODNet on Hugging Face · Apache-2.0",
                        "https://huggingface.co/Xenova/modnet",
                    );
                }
                _ => {}
            }
        }
        if self.model_kind.is_onnx() {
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
                ui.label(muted("Requires a compatible runtime and drivers. Check for CPU fallback with the product-images profile command."));
            }
            ui.checkbox(
                &mut o.keep_alpha,
                "Skip the model for photos with fully transparent pixels",
            );
            blurb(
                ui,
                LOCK,
                "Use trusted models only. Check & use loads the model now and downloads missing Hub weights. Save settings defers loading until the first batch. Photos stay on your computer.",
            );
        } else {
            o.device = Device::Cpu;
            o.keep_alpha = false;
        }
        valid
    }
    fn model_actions(&mut self, ui: &mut Ui, valid: bool) {
        if self.model_kind.is_onnx() {
            ui.add_space(8.);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(valid, |ui| primary(ui, AI, "Check & use"))
                    .inner
                    .clicked()
                {
                    self.prepare_model();
                }
                if ui
                    .add_enabled_ui(valid, |ui| button(ui, SAVE, "Save settings"))
                    .inner
                    .clicked()
                {
                    self.choose_model();
                }
                if flat(ui, "", "Cancel").clicked() {
                    ui.close();
                }
            });
        } else if action_row(ui, CHECK, "Use these settings", valid) {
            self.choose_model();
        }
    }
    fn store_form(&mut self, ui: &mut Ui) {
        if let Some(store) = self.store.clone() {
            ui.label(title(store.domain(), 17.));
            ui.label(muted(format!(
                "{}  ·  {}  ·  Read-only",
                quantity(self.photos.len(), "image"),
                if store.admin() {
                    "Admin catalog"
                } else {
                    "Published products"
                }
            )));
            if let Some(c) = &self.coverage {
                ui.label(muted(format!(
                    "{}  ·  {}  ·  {} without photos",
                    quantity(c.products, "product"),
                    quantity(c.unique_media, "unique media ID"),
                    quantity(c.without_images.len(), "product")
                )));
                if !c.without_images.is_empty() {
                    ui.collapsing("Products without photos", |ui| {
                        ui.label(muted("These products have no image in this catalog. Videos and 3D models are excluded."));
                        ScrollArea::vertical().id_salt("products-without-images").max_height(144.)
                            .show_rows(ui, 25., c.without_images.len(), |ui, range| {
                                for p in &c.without_images[range] {
                                    ui.horizontal(|ui| {
                                        if let Some(link) = crate::shopify::admin_url(store.domain(), &p.product_id) {
                                            ui.hyperlink_to("Open", link);
                                        }
                                        ui.add(Label::new(&p.title).truncate()).on_hover_text(&p.handle);
                                    });
                                }
                            });
                    });
                }
            }
            if let Some(last) = self.last_sync {
                let mins = last.elapsed().as_secs() / 60;
                let ago = match mins {
                    0 => "just now".into(),
                    1 => "1 minute ago".into(),
                    _ => format!("{mins} minutes ago"),
                };
                ui.label(muted(format!("Last completed sync: {ago}")));
                ui.ctx().request_repaint_after(Duration::from_secs(30));
            }
            if let Some(message) = &self.sync_problem {
                inline_error(ui, message);
                if self.next_sync.is_some() && self.prefs.auto_sync {
                    ui.label(muted("Luxor will try again at the next scheduled refresh."));
                }
            }
            if store.admin() {
                ui.collapsing("Renew Admin access", |ui| {
                    ui.label(muted("Use a new read_products token for this store. The current catalog stays open during verification."));
                    token_field(ui, &mut self.token);
                    if ui.add_enabled_ui(!self.token.trim().is_empty(), |ui|
                        button(ui, LOCK, "Verify token & sync")
                    ).inner.clicked() {
                        let token = std::mem::take(&mut *self.token);
                        if let Err(e) = self.renew_admin(&store, token) {
                            self.dialog_error = Some(e.to_string());
                        }
                    }
                });
            } else {
                let mut reopen = self.prefs.public_store.as_deref() == Some(store.domain());
                if ui
                    .checkbox(&mut reopen, "Connect to this published catalog at startup")
                    .changed()
                {
                    self.prefs.remember_store(&store, reopen);
                    self.save_prefs();
                }
            }
            if self.next_sync.is_none() {
                ui.label(
                    RichText::new(if store.admin() {
                        "Sync paused. Retry or renew Admin access with a fresh token."
                    } else {
                        "Sync paused. Choose Sync now to refresh this catalog."
                    })
                    .color(WARN),
                );
            } else if self.sync_problem.is_none() {
                section(ui, "Changes since your last check");
                if let Some(c) = &self.changes {
                    if c.has_baseline {
                        ui.label(format!(
                            "{} new  ·  {} replaced  ·  {} moved  ·  {} removed",
                            c.added, c.replaced, c.moved, c.removed
                        ));
                    }
                    if c.unavailable > 0 {
                        ui.label(muted(format!(
                            "{} unavailable. Sync all photos to save the comparison.",
                            c.unavailable
                        )));
                    } else {
                        ui.label(muted("Counts refer to listing photos. Refreshes keep these changes visible until you mark them as seen."));
                    }
                }
                ui.horizontal_wrapped(|ui|{
                    if self.changes.as_ref().is_some_and(|c|c.count()>0) && button(ui,EYE,"View changes").clicked(){
                        self.switch(Page::Catalog);
                        self.gallery_scope=GalleryScope::Changed;
                        self.dialog=None;
                    }
                    if self.changes.as_ref().is_none_or(|c|c.unavailable==0 && c.count()+c.removed>0)
                        && self.photos.iter().all(|p|p.eligible())
                        && flat(ui,CHECK,"Mark changes as seen").clicked(){
                        match Changes::acknowledge(&store,&mut self.photos) {
                            Ok(c)=>{
                                self.changes=Some(c);
                                if self.gallery_scope==GalleryScope::Changed{self.gallery_scope=GalleryScope::All;}
                                self.message="Saved the current catalog for comparison. Your listings are unchanged.".into();
                            }
                            Err(e)=>self.dialog_error=Some(format!("{e:#}"))
                        }
                    }
                });
            }
        } else {
            ui.label("Sync listing images for a local review. Luxor never changes your store.");
            if let Some(domain) = &self.prefs.public_store
                && flat(
                    ui,
                    X,
                    &format!("Stop connecting to {} at startup", compact(domain, 30)),
                )
                .clicked()
            {
                self.prefs.public_store = None;
                self.save_prefs();
            }
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.admin_access, false, "Published products");
                ui.selectable_value(&mut self.admin_access, true, "Admin catalog");
            });
            section(ui, "Store domain or Shopify admin URL");
            ui.add(
                TextEdit::singleline(&mut self.shop_name)
                    .desired_width(f32::INFINITY)
                    .hint_text("your-shop.myshopify.com"),
            );
            if !self.shop_name.trim().is_empty() {
                match Store::published(&self.shop_name) {
                    Ok(store) if !self.admin_access || store.domain() != "mock.shop" => {
                        ui.label(muted(format!("Connecting to {}", store.domain())));
                    }
                    _ => {
                        ui.colored_label(
                            WARN,
                            "Use your myshopify.com domain or an admin.shopify.com/store/… URL.",
                        );
                    }
                }
            }
            if self.admin_access {
                section(ui, "Admin API access token");
                token_field(ui, &mut self.token);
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
        let old = (self.prefs.auto_sync, self.prefs.interval_minutes);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.prefs.auto_sync, "Auto-sync while Luxor is open");
            ui.add_enabled_ui(self.prefs.auto_sync, |ui| {
                ui.add(
                    DragValue::new(&mut self.prefs.interval_minutes)
                        .range(5..=1440)
                        .prefix("Every ")
                        .suffix(" min"),
                );
            });
        });
        if old != (self.prefs.auto_sync, self.prefs.interval_minutes) {
            self.save_prefs();
            if self.next_sync.is_some() {
                self.next_sync =
                    Some(Instant::now() + Duration::from_secs(60 * self.prefs.interval_minutes));
            }
        }
    }
    fn store_actions(&mut self, ui: &mut Ui) {
        if let Some(store) = self.store.clone() {
            ui.separator();
            ui.horizontal(|ui| {
                if primary(ui, SYNC, "Sync now").clicked() {
                    self.sync(store);
                }
                if button(ui, X, "Disconnect").clicked() {
                    if self
                        .store
                        .as_ref()
                        .is_some_and(|s| self.prefs.public_store.as_deref() == Some(s.domain()))
                    {
                        self.prefs.public_store = None;
                        self.save_prefs();
                    }
                    self.clear_store();
                    self.photos.clear();
                    self.shop_name.clear();
                    self.dialog = None;
                    self.switch(Page::Catalog);
                    self.message =
                        "Store disconnected. Local copies remain in the app data folder.".into();
                }
            });
        } else {
            if !self.photos.is_empty() {
                ui.label(muted("Connecting replaces the catalog view and clears its selections. Your files and batches stay on disk."));
            }
            let enabled = Store::published(&self.shop_name)
                .is_ok_and(|s| !self.admin_access || s.domain() != "mock.shop")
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
    fn group_form(&mut self, ui: &mut Ui, mark: Mark) {
        let selection = &mut self.review_selection;
        let count = selection.rows.len();
        let mut warnings = 0;
        let mut masks = 0;
        let mut links = 0;
        for &i in &selection.rows {
            let row = &self.rows[i];
            warnings += usize::from(row.warning());
            masks += usize::from(row.inferred());
            links += row.item.input.listing_count();
        }
        ui.label(title(
            format!(
                "{}  ·  {}",
                quantity(count, "pending result"),
                quantity(masks, "new mask")
            ),
            17.,
        ));
        if links > 0 {
            ui.label(muted(format!(
                "This decision covers {}. Nothing will be published.",
                quantity(links, "selected Shopify listing photo")
            )));
        }
        if warnings > 0 {
            blurb(
                ui,
                WARNING,
                &format!(
                    "Results with warnings: {warnings}. Check the mask, framing and image detail before approval."
                ),
            );
        }
        let approve = mark == Mark::Approved;
        if approve {
            ui.label("These results will be included in Export approved. Luxor verifies the saved files first.");
            ui.checkbox(
                &mut selection.confirmed,
                "I’ve reviewed all selected photos.",
            );
        } else {
            ui.label("Flagged results stay in this batch for another look. They are excluded from Export approved.");
        }
        let (icon, action) = if approve {
            (CHECK, "Approve")
        } else {
            (FLAG, "Flag")
        };
        if action_row(
            ui,
            icon,
            &format!("{action} {count}"),
            count > 0 && (!approve || selection.confirmed),
        ) {
            self.mark_selected(mark);
        }
    }
    fn reprocess_form(&mut self, ui: &mut Ui) {
        let ids = self.review_indices();
        ui.label(title(format!("{} matching inputs", ids.len()), 17.));
        self.background_form(ui);
        ui.label("Use the saved inputs before edits in this batch. A batch made with Reuse cutouts starts from those cutouts.");
        ui.label(muted(format!(
            "{}  ·  {}",
            self.model_label,
            layout_text(&self.preset_draft)
        )));
        if self.options.keep_alpha {
            ui.label(muted("Existing transparency will be preserved. To try a model on these images, disable the transparency shortcut under Local models."));
        }
        if let Some(adapter) = &self.options.adapter {
            blurb(
                ui,
                WARNING,
                &format!("Runs your trusted executable: {}", adapter.display()),
            );
        } else if self.options.model != "alpha" && self.options.model != "frame" {
            blurb(
                ui,
                AI,
                "Only run models you trust. Missing Hub weights will be downloaded on first use.",
            );
        }
        ui.label(muted("Earlier results, corrections and decisions stay in the current batch. Changed source files are rejected."));
        section(ui, "Save a new batch in");
        ui.add(Label::new(muted(self.prefs.folder.display().to_string())).truncate())
            .on_hover_text(self.prefs.folder.display().to_string());
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal(|ui| {
                if flat(ui, AI, "Change model").clicked() {
                    self.modal(Dialog::Model);
                }
                if flat(ui, RULES, "Edit standards").clicked() {
                    self.modal(Dialog::Standards);
                }
            })
        });
    }
    fn run_form(&mut self, ui: &mut Ui) {
        let opts = self.options_for_selection();
        let n = self.selected();
        let label = if opts == self.options {
            &self.model_label
        } else {
            "Use transparency"
        };
        ui.label(title(format!("{n} selected  ·  {label}"), 17.));
        self.background_form(ui);
        ui.label(muted(format!(
            "{}  ·  This batch only",
            layout_text(&self.preset_draft)
        )));
        let term = self.search.trim().to_lowercase();
        let hidden: Vec<_> = self
            .photos
            .iter()
            .enumerate()
            .filter_map(|(i, photo)| {
                (photo.selected && !photo.visible(self.filter, self.gallery_scope, &term))
                    .then_some(i)
            })
            .collect();
        if !hidden.is_empty() {
            ui.colored_label(
                WARN,
                format!(
                    "Selected photos outside the current filter: {}",
                    hidden.len()
                ),
            );
            if ui
                .add_enabled_ui(!self.busy(), |ui| button(ui, X, "Deselect hidden photos"))
                .inner
                .clicked()
            {
                for i in hidden {
                    self.photos[i].selected = false;
                }
                self.catalog_anchor = None;
                if self.selected() == 0 {
                    ui.close();
                }
                self.layout_sources(&Dialog::Run);
                return;
            }
        }
        if self.store.is_some() {
            let unique = self
                .photos
                .iter()
                .filter(|p| p.selected && p.eligible())
                .filter_map(|p| p.input.as_ref().map(|i| i.shared_key()))
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            if unique < n {
                let unit = if unique == 1 { "photo" } else { "photos" };
                if ui
                    .checkbox(
                        &mut self.prefs.group_shared,
                        format!("Process shared images once  ·  {unique} unique {unit}"),
                    )
                    .changed()
                {
                    self.save_prefs();
                }
                ui.label(muted(
                    "Identical files share one result. The approved export keeps all selected listing references.",
                ));
            }
        }
        if self.options.model != opts.model && opts.model == "alpha" {
            blurb(
                ui,
                GOOD,
                "Every selected image has transparent padding. This batch can skip the model.",
            );
        } else if matches!(opts.model.as_str(), "birefnet" | "birefnet-512" | "modnet") {
            blurb(
                ui,
                AI,
                match opts.model.as_str() {
                    "birefnet-512" => {
                        "BiRefNet Lite 512 runs locally. First use downloads 183 MiB from Hugging Face."
                    }
                    "birefnet" => {
                        "BiRefNet Lite 1024 uses substantial memory. Allow at least 8 GiB free. First use downloads 214 MiB from Hugging Face."
                    }
                    _ => {
                        "MODNet runs locally. First use downloads 25 MiB of model weights from Hugging Face."
                    }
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
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal(|ui| {
                if flat(ui, AI, "Change model").clicked() {
                    self.modal(Dialog::Model);
                }
                if flat(ui, RULES, "Edit standards").clicked() {
                    self.modal(Dialog::Standards);
                }
            })
        });
    }
    fn listings(&mut self, ui: &mut Ui, n: usize) {
        let Some(row) = self.rows.get(n) else {
            ui.close();
            return;
        };
        let input = &row.item.input;
        ui.add(Label::new(title(&input.label, 17.)).truncate())
            .on_hover_text(&input.label);
        ui.label(muted("These are the selected listing photos at the time of processing. One review decision applies to all of them. Check live positions before making any changes in Shopify."));
        ui.add(
            TextEdit::singleline(&mut self.listing_search)
                .desired_width(f32::INFINITY)
                .hint_text("Search by product, handle or ID"),
        );
        let term = self.listing_search.trim().to_lowercase();
        let matches: Vec<_> = input
            .placements
            .iter()
            .filter(|p| {
                term.is_empty()
                    || p.title.to_lowercase().contains(&term)
                    || p.handle.to_lowercase().contains(&term)
                    || p.media_id.to_lowercase().contains(&term)
                    || p.product_id.to_lowercase().contains(&term)
            })
            .collect();
        if input.placements.is_empty() {
            // Earlier batch formats stored the ID pairs without product labels.
            for pair in input.listing.iter().chain(&input.other_listings) {
                if pair.to_lowercase().contains(&term) {
                    ui.label(pair);
                }
            }
            return;
        }
        ui.label(muted(format!(
            "{} of {}",
            matches.len(),
            quantity(input.listing_count(), "listing photo")
        )));
        let height = (ui.ctx().content_rect().height() - 336.).clamp(145., 425.);
        ScrollArea::vertical()
            .id_salt(("listing-links", n, &term))
            .max_height(height)
            .show_rows(ui, 58., matches.len(), |ui, range| {
                for &p in &matches[range] {
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 58.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let width = (ui.available_width() - 88.).max(150.);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                ui.spacing_mut().item_spacing.y = 2.;
                                ui.add(Label::new(title(&p.title, 15.)).truncate())
                                    .on_hover_text(&p.title);
                                let pos = if p.first_photo {
                                    format!("First photo · #{}", p.position)
                                } else {
                                    format!("Photo #{}", p.position)
                                };
                                ui.add(
                                    Label::new(muted(format!("{pos}  ·  {}", p.handle))).truncate(),
                                )
                                .on_hover_text(format!(
                                    "{}\n{}\n{}",
                                    p.store, p.product_id, p.media_id
                                ));
                            });
                            if let Some(url) = crate::shopify::admin_url(&p.store, &p.product_id) {
                                ui.hyperlink_to("Open", url)
                                    .on_hover_text("Open this product in Shopify admin");
                            }
                        },
                    );
                }
            });
    }
    fn inspect(&mut self, ui: &mut Ui, n: usize) {
        let Some(photo) = self.photos.get_mut(n) else {
            ui.close();
            return;
        };
        let State(icon, label, fg, bg) = audit_status(photo);
        ui.label(title(photo.title(), 17.));
        if let Some(listing) = &photo.listing {
            let position = if listing.first_photo {
                "First photo"
            } else {
                "Additional photo"
            };
            let usage = match listing.uses {
                1 => "Only on this product".to_owned(),
                n => format!("Shared by {n} products"),
            };
            ui.label(muted(format!(
                "{position}  ·  Gallery position {}  ·  {usage}",
                listing.position
            )));
            if let Some(change) = photo.change {
                badge(ui, SYNC, change.label(), BLUE, ICE);
            }
        }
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
            let hash = input.source_sha256.as_deref();
            if let Some(tex) = self.thumbs.get(&input.path, true, hash) {
                paint_texture(ui.painter(), &tex, fit(rect, tex.size_vec2()));
            } else if self.thumbs.failed(&input.path, true, hash) {
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "File missing or changed. Recheck the catalog.",
                    display(16.),
                    RED,
                );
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
            && let Some(url) = listing.admin_url(store)
        {
            ui.hyperlink_to("Open product in Shopify", url);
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
            self.catalog_anchor = Some(n);
            ui.close();
        }
    }
    fn help(&mut self, ui: &mut Ui) {
        for (head, body) in [
            (
                "1   Add product photos",
                "Use Ctrl / Cmd + O, drop a folder, or connect a Shopify store. The eye explains a photo’s status. Click a photo to select it, then Shift-click another for a range. Hidden photos are skipped.",
            ),
            (
                "2   Choose a standard and model",
                "Set canvas, subject size and placement. Use a local model to remove backgrounds or use the existing transparency.",
            ),
            (
                "3   Process and review",
                "Select photos and press Ctrl / Cmd + Enter. In Review, choose Compare originals and sort by Check first or Most enlarged. New masks shows every model or adapter cutout. Open a result and use ← / → to navigate, A to approve and F to flag. Shift + A / F also advances. Shift-click checkboxes to select a range.",
            ),
            (
                "4   Correct a mask",
                "E erases, R restores and M changes the view. Remove piece deletes a disconnected area. Fill gap (G) restores an enclosed hole. Use Outline (P) or Trace box (B), drag corners, then erase, restore or keep the inside. Undo with Ctrl / Cmd + Z.",
            ),
            (
                "5   Export approved images",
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
                crate::create_private_dir(&dir, true)?;
                Ok(dir)
            }) {
                Ok(dir) => self.open_folder(&dir),
                Err(e) => self.dialog_error = Some(e.to_string()),
            }
        }
        ui.label(muted("Luxor Product Images · MIT licensed. Models, runtime and fonts have their own licenses."));
    }
}
