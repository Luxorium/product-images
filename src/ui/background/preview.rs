//! Load a single pinned subject off the UI thread. Reading a preview never
//! invokes a model. Inference requires the separate, explicit preview action.
use super::super::{thumbs, widgets::*};
use crate::{
    batch::{Controls, Input},
    hub, imaging,
    model::{Engine, Options},
    preset::Preset,
};
use anyhow::{Context as _, Result, ensure};
use eframe::egui::*;
use image::RgbaImage;
use std::{path::PathBuf, sync::mpsc, thread};

#[derive(Clone)]
pub(in crate::ui) struct Source {
    path: PathBuf,
    hash: String,
    options: Options,
    pub label: String,
}

impl Source {
    pub(super) fn pinned(input: &Input, options: Options) -> Result<Self> {
        Ok(Self {
            path: input.path.clone(),
            hash: input
                .source_sha256
                .clone()
                .context("No saved photo checksum")?,
            options,
            label: input.label.clone(),
        })
    }

    fn read(&self) -> Result<RgbaImage> {
        let bytes = imaging::read_bytes(&self.path)?;
        ensure!(
            hub::hex(&bytes) == self.hash,
            "Photo changed. Recheck the source first."
        );
        Ok(imaging::decode(&bytes)?.into_rgba8())
    }

    fn prepared(&self) -> Result<Option<Subject>> {
        let keep = self.options.adapter.is_none() && self.options.model == "frame";
        let alpha = self.options.adapter.is_none() && self.options.model == "alpha";
        if !keep && !alpha && !self.options.keep_alpha {
            return Ok(None);
        }
        let photo = self.read()?;
        if keep || (self.options.keep_alpha && photo.pixels().any(|p| p[3] == 0)) {
            return Subject::new(photo).map(Some);
        }
        if alpha {
            ensure!(
                photo.pixels().any(|p| p[3] < 255),
                "Opaque photo. Choose a cutout model."
            );
            return Subject::new(photo).map(Some);
        }
        Ok(None)
    }

    pub(in crate::ui) fn infer(
        &self,
        ctrl: &Controls,
        log: &mut dyn FnMut(String),
    ) -> Result<Subject> {
        ensure!(
            self.options.adapter.is_none(),
            "Adapters run in a batch only"
        );
        let photo = self.read()?;
        let mut engine = Engine::load_controlled(&self.options, ctrl, log)?;
        ensure!(ctrl.ready(), "Stopped");
        log("Previewing one photo on this device…".into());
        let cutout = engine.cutout(photo)?;
        ensure!(ctrl.ready(), "Stopped");
        Subject::new(cutout)
    }
}

pub(in crate::ui) struct Subject {
    trimmed: [u32; 2],
    image: ColorImage,
}

impl Subject {
    fn new(photo: RgbaImage) -> Result<Self> {
        let [x, y, r, b] = imaging::bounds(&photo).context("The cutout is empty")?;
        let trimmed = [r - x, b - y];
        let pixels = if trimmed == [photo.width(), photo.height()] {
            photo
        } else {
            image::imageops::crop_imm(&photo, x, y, r - x, b - y).to_image()
        };
        Ok(Self {
            trimmed,
            image: thumbs::preview(pixels.into(), 512),
        })
    }
    fn texture(self, ctx: &Context) -> Product {
        Product {
            trimmed: self.trimmed,
            texture: ctx.load_texture("layout-subject", self.image, TextureOptions::LINEAR),
        }
    }
}

struct Product {
    trimmed: [u32; 2],
    texture: TextureHandle,
}

enum State {
    Loading,
    Sample,
    NeedsModel,
    Ready(Product),
    Failed(String),
}

type Loaded = (u64, Result<Option<Subject>>);

pub(super) struct Preview {
    queue: mpsc::SyncSender<(u64, Option<Source>)>,
    results: mpsc::Receiver<Loaded>,
    generation: u64,
    pub source: Option<Source>,
    queued: bool,
    sample: Option<Product>,
    state: State,
}

impl Preview {
    pub fn new(ctx: &Context) -> Self {
        let (queue, rx) = mpsc::sync_channel::<(u64, Option<Source>)>(1);
        let (tx, results) = mpsc::sync_channel(2);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let mut sample = false;
            for (id, source) in rx {
                // Load the illustration lazily; a normal catalog or review session
                // never needs to decode it.
                if !sample {
                    let bytes = include_bytes!("../../../assets/perfume.png");
                    let result = imaging::decode(bytes)
                        .and_then(|im| Subject::new(im.into_rgba8()))
                        .map(Some);
                    if tx.send((0, result)).is_err() {
                        break;
                    }
                    sample = true;
                    ctx.request_repaint();
                }
                if let Some(source) = source
                    && tx.send((id, source.prepared())).is_err()
                {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            queue,
            results,
            generation: 0,
            source: None,
            queued: false,
            sample: None,
            state: State::Sample,
        }
    }

    pub fn set(&mut self, source: Result<Option<Source>>) {
        self.generation += 1;
        self.queued = false;
        self.source = None;
        self.state = match source {
            Ok(Some(s)) => {
                self.source = Some(s);
                State::Loading
            }
            Ok(None) => State::Sample,
            Err(e) => State::Failed(format!("{e:#}")),
        };
    }

    pub fn finish(&mut self, ctx: &Context, subject: Subject) {
        self.state = State::Ready(subject.texture(ctx));
    }

    pub fn update(&mut self, ctx: &Context) {
        while let Ok((id, result)) = self.results.try_recv() {
            if id == 0 {
                if let Ok(Some(subject)) = result {
                    self.sample = Some(subject.texture(ctx));
                }
            } else if id == self.generation {
                self.state = match result {
                    Ok(Some(subject)) => State::Ready(subject.texture(ctx)),
                    Ok(None) => State::NeedsModel,
                    Err(e) => State::Failed(format!("{e:#}")),
                };
            }
        }
        if !self.queued
            && (matches!(self.state, State::Loading)
                || (matches!(self.state, State::Sample) && self.sample.is_none()))
        {
            let request = (self.generation, self.source.clone());
            match self.queue.try_send(request) {
                Ok(()) => self.queued = true,
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.state = State::Failed("Preview unavailable".into())
                }
                Err(mpsc::TrySendError::Full(_)) => {}
            }
        }
    }

    pub fn needs_model(&self) -> bool {
        matches!(self.state, State::NeedsModel)
    }

    pub fn can_infer(&self) -> bool {
        self.needs_model()
            && self
                .source
                .as_ref()
                .is_some_and(|s| s.options.adapter.is_none())
    }

    pub fn caption(&self) -> &str {
        match &self.state {
            State::Sample | State::NeedsModel => "Sample layout",
            State::Loading => "Loading preview…",
            State::Failed(_) => "Preview unavailable",
            State::Ready(_) => self.source.as_ref().map_or("Product", |s| s.label.as_str()),
        }
    }

    pub fn draw(&self, ui: &mut Ui, area: Rect, p: &Preset) {
        let painter = ui.painter();
        painter.rect_filled(area, 11, SURFACE);
        if p.bounds().is_err() {
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                "Check layout",
                display(14.),
                WARN,
            );
            return;
        }
        let [w, h] = p.canvas.map(|v| v as f32);
        let rect = fit(area.shrink(6.), vec2(w, h));
        if let Some([r, g, b]) = p.background {
            painter.rect_filled(rect, 0, Color32::from_rgb(r, g, b));
        } else {
            checker(painter, rect, 10.);
        }
        let product = match &self.state {
            State::Ready(v) => Some(v),
            State::NeedsModel | State::Sample => self.sample.as_ref(),
            _ => None,
        };
        if let Some(item) = product {
            if let Ok(([x, y], [sw, sh])) = imaging::placement(item.trimmed, p) {
                let scale = rect.size() / vec2(w, h);
                let image = Rect::from_min_size(
                    rect.min + scale * vec2(x as f32, y as f32),
                    scale * vec2(sw as f32, sh as f32),
                );
                paint_texture(
                    &painter.with_clip_rect(rect.intersect(painter.clip_rect())),
                    &item.texture,
                    image,
                );
            } else {
                message(painter, rect, "Held by size policy");
            }
        } else if let State::Failed(error) = &self.state {
            message(painter, rect, "Preview unavailable");
            ui.interact(area, ui.id().with("error"), Sense::hover())
                .on_hover_text(error);
        } else {
            Spinner::new().paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(24.)));
        }
        ui.painter()
            .rect_stroke(rect, 0, stroke(1., LINE), StrokeKind::Outside);
    }
}

fn message(painter: &Painter, rect: Rect, text: &str) {
    let bg = Rect::from_center_size(rect.center(), vec2(158., 30.));
    painter.rect_filled(bg, 7, WHITE);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        display(13.),
        WARN,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn auto_preview_trims_verified_alpha_without_running_models_or_adapters() {
        let tmp = tempfile::tempdir().unwrap();
        let mut input = Input::local(tmp.path().join("trio.png"));
        let mut im = RgbaImage::new(100, 100);
        im[(20, 8)] = Rgba([255, 255, 255, 255]);
        im[(74, 64)] = Rgba([20, 30, 40, 7]);
        im.save(&input.path).unwrap();
        assert!(Source::pinned(&input, Options::default()).is_err());
        input.source_sha256 = Some(hub::digest(&input.path).unwrap());
        let prepared = Source::pinned(&input, Options::default()).unwrap();
        let subject = prepared.prepared().unwrap().unwrap();
        assert_eq!(subject.trimmed, [55, 57]);
        let mut inference = prepared.clone();
        inference.options.model = "missing-model.onnx".into();
        assert!(inference.prepared().unwrap().is_none());
        inference.options.keep_alpha = true;
        assert_eq!(
            inference.prepared().unwrap().unwrap().trimmed,
            subject.trimmed
        );
        inference.options.adapter = Some(tmp.path().join("adapter"));
        let err = inference
            .infer(&Controls::default(), &mut |_| {})
            .err()
            .unwrap();
        assert!(err.to_string().contains("Adapters"));
        im[(0, 0)] = Rgba([12, 34, 56, 255]);
        im.save(&input.path).unwrap();
        assert!(prepared.prepared().is_err());
        assert!(inference.prepared().is_err());
    }

    #[test]
    fn previous_photo_cannot_replace_the_current_preview() {
        let ctx = Context::default();
        let mut preview = Preview::new(&ctx);
        let (tx, rx) = mpsc::channel();
        preview.results = rx;
        preview.set(Ok(None));
        let old = preview.generation;
        preview.set(Ok(None));
        let current = preview.generation;
        tx.send((current, Ok(None))).unwrap();
        tx.send((old, Err(anyhow::anyhow!("late failure"))))
            .unwrap();
        preview.update(&ctx);
        assert!(preview.needs_model());
    }
}
