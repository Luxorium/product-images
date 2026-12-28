//! Visible cells request thumbnails on demand. Never keep an entire catalog in GPU memory.
use super::widgets;
use eframe::egui::{self, Context, TextureHandle, TextureOptions};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

type Key = (PathBuf, u32);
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
            for (path, size) in req {
                let im = crate::imaging::read_image(&path).ok().map(|source| {
                    let thumb = if source.width().max(source.height()) > size {
                        source.thumbnail(size, size).into_rgba8()
                    } else {
                        source.into_rgba8()
                    };
                    widgets::rgba(&thumb)
                });
                if tx.send(((path, size), im)).is_err() {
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
            let large = key.1 > 512;
            let texture =
                image.map(|image| ctx.load_texture("preview", image, TextureOptions::LINEAR));
            self.cache.insert(
                key,
                Cached {
                    texture,
                    used: self.clock,
                },
            );
            let same = |k: &&Key| (k.1 > 512) == large;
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
    pub fn get(&mut self, path: &Path, large: bool) -> Option<TextureHandle> {
        self.clock += 1;
        let key = (path.to_owned(), if large { 1800 } else { 384 });
        if let Some(cached) = self.cache.get_mut(&key) {
            cached.used = self.clock;
            return cached.texture.clone();
        }
        if !self.loading.contains(&key) && self.queue.try_send(key.clone()).is_ok() {
            self.loading.insert(key);
        }
        None
    }
    pub fn failed(&self, path: &Path, large: bool) -> bool {
        self.cache
            .get(&(path.to_owned(), if large { 1800 } else { 384 }))
            .is_some_and(|c| c.texture.is_none())
    }
}
