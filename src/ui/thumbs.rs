//! Visible cells request thumbnails on demand. Never keep an entire catalog in GPU memory.
use super::widgets;
use eframe::egui::{self, Context, TextureHandle, TextureOptions};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

// A file can be replaced under the same name between two batches. Never
// present the replacement as the original that produced a saved result.
#[derive(Clone, Hash, Eq, PartialEq)]
struct Key {
    path: PathBuf,
    size: u32,
    digest: Option<String>,
}

impl Key {
    fn new(path: &Path, large: bool, digest: Option<&str>) -> Self {
        Self {
            path: path.to_owned(),
            size: if large { 1800 } else { 384 },
            digest: digest.map(str::to_owned),
        }
    }

    fn load(&self) -> Option<egui::ColorImage> {
        let bytes = crate::imaging::read_bytes(&self.path).ok()?;
        if let Some(pin) = self.digest.as_ref()
            && &crate::hub::hex(&bytes) != pin
        {
            return None;
        }
        let photo = crate::imaging::decode(&bytes).ok()?;
        drop(bytes);
        Some(preview(photo, self.size))
    }
}

/// Transparent source pixels can contain the old background, especially in
/// native cutouts. Blend colors by coverage before making a smaller preview.
pub(super) fn preview(source: image::DynamicImage, size: u32) -> egui::ColorImage {
    if source.width().max(source.height()) <= size {
        return widgets::rgba(&source.into_rgba8());
    }
    if !source.color().has_alpha() {
        return widgets::rgba(&source.thumbnail(size, size).into_rgba8());
    }
    let mut photo = source.into_rgba8();
    for p in photo.pixels_mut() {
        let a = u16::from(p[3]);
        if a < 255 {
            for c in &mut p.0[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
    let thumb = image::DynamicImage::ImageRgba8(photo)
        .thumbnail(size, size)
        .into_rgba8();
    egui::ColorImage::from_rgba_premultiplied(
        [thumb.width() as usize, thumb.height() as usize],
        &thumb,
    )
}

struct Cached {
    texture: Option<TextureHandle>,
    used: u64,
}
pub struct Thumbs {
    queue: mpsc::SyncSender<Key>,
    ready: mpsc::Receiver<(Key, Option<egui::ColorImage>)>,
    loading: HashSet<Key>,
    cache: HashMap<Key, Cached>,
    clock: u64,
}

impl Thumbs {
    pub fn new(ctx: &Context) -> Self {
        let (queue, req) = mpsc::sync_channel::<Key>(24);
        let (tx, ready) = mpsc::sync_channel(8);
        let ctx = ctx.clone();
        thread::spawn(move || {
            for key in req {
                let im = key.load();
                if tx.send((key, im)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            queue,
            ready,
            cache: HashMap::new(),
            loading: HashSet::new(),
            clock: 0,
        }
    }
    pub fn update(&mut self, ctx: &Context) {
        while let Ok((key, image)) = self.ready.try_recv() {
            self.loading.remove(&key);
            // A detail view can discover that an already cached gallery file
            // is missing or has changed. Retire both sizes until an explicit
            // retry. Preserve other batches that pin a different digest.
            if image.is_none() {
                for (other, cached) in &mut self.cache {
                    if key.path == other.path && key.digest == other.digest {
                        cached.texture = None;
                    }
                }
            }
            let large = key.size > 512;
            let texture =
                image.map(|image| ctx.load_texture("preview", image, TextureOptions::LINEAR));
            self.cache.insert(
                key,
                Cached {
                    texture,
                    used: self.clock,
                },
            );
            let same = |k: &&Key| (k.size > 512) == large;
            if self.cache.keys().filter(same).count() > if large { 5 } else { 112 }
                && let Some(key) = self
                    .cache
                    .iter()
                    .filter(|(k, _)| same(k))
                    .min_by_key(|(_, v)| v.used)
                    .map(|(k, _)| k.clone())
            {
                self.cache.remove(&key);
            }
        }
    }
    pub fn get(&mut self, path: &Path, large: bool, digest: Option<&str>) -> Option<TextureHandle> {
        self.clock += 1;
        let key = Key::new(path, large, digest);
        if let Some(cached) = self.cache.get_mut(&key) {
            cached.used = self.clock;
            return cached.texture.clone();
        }
        if !self.loading.contains(&key) && self.queue.try_send(key.clone()).is_ok() {
            self.loading.insert(key);
        }
        None
    }
    pub fn failed(&self, path: &Path, large: bool, digest: Option<&str>) -> bool {
        self.cache
            .get(&Key::new(path, large, digest))
            .is_some_and(|c| c.texture.is_none())
    }
    pub fn retry_failed(&mut self) {
        // Retry only on request. Visible cells will enqueue the original
        // digest again, so replacing the file still cannot change the preview.
        self.cache.retain(|_, entry| entry.texture.is_some());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn failed_detail_invalidates_only_the_matching_thumbnail() {
        use super::*;
        let ctx = Context::default();
        let path = Path::new("product.png");
        let mut thumbs = Thumbs::new(&ctx);
        let (tx, ready) = mpsc::channel();
        thumbs.ready = ready;
        for pin in ["old", "new"] {
            tx.send((
                Key::new(path, false, Some(pin)),
                Some(egui::ColorImage::filled([2, 2], egui::Color32::WHITE)),
            ))
            .unwrap();
        }
        thumbs.update(&ctx);
        assert!(thumbs.get(path, false, Some("old")).is_some());
        tx.send((Key::new(path, true, Some("old")), None)).unwrap();
        thumbs.update(&ctx);
        assert!(thumbs.failed(path, false, Some("old")));
        assert!(thumbs.failed(path, true, Some("old")));
        thumbs.retry_failed();
        assert!(!thumbs.failed(path, false, Some("old")));
        assert!(thumbs.get(path, false, Some("new")).is_some());
    }

    #[test]
    fn the_same_path_can_represent_two_distinct_catalog_versions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("product.png");
        let replace = |red| {
            image::RgbaImage::from_pixel(3, 3, image::Rgba([red, 40, 50, 255]))
                .save(&path)
                .unwrap();
            crate::hub::digest(&path).unwrap()
        };
        let first = replace(1);
        let original = super::Key::new(&path, true, Some(&first));
        assert_eq!(original.load().unwrap().pixels[0].r(), 1);
        let second = replace(250);
        let changed = super::Key::new(&path, true, Some(&second));
        assert!(original != changed);
        assert!(original.load().is_none());
        assert_eq!(changed.load().unwrap().pixels[0].r(), 250);
        replace(1);
        assert!(original.load().is_some());
        assert!(changed.load().is_none());
    }

    #[test]
    fn transparent_pixels_do_not_tint_the_preview() {
        let im = image::RgbaImage::from_fn(4, 4, |x, _| {
            if x < 2 {
                image::Rgba([0, 215, 0, 255])
            } else {
                image::Rgba([255, 0, 255, 0])
            }
        });
        let thumb = super::preview(im.into(), 1);
        let [r, g, b, a] = thumb.pixels[0].to_array();
        assert_eq!((r, b), (0, 0));
        assert!((127..=128).contains(&a) && (107..=108).contains(&g));
    }
}
