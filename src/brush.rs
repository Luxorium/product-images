//! Non-destructive mask painting. Coordinates and radii are in oriented source pixels.
mod polygon;
pub use polygon::{MAX_POINTS, Region};

use anyhow::{Result, ensure};
use image::{GrayImage, Luma, RgbaImage};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Restore,
    Erase,
}

pub struct Brush {
    pub radius: f32,
    pub softness: f32,
    pub tool: Tool,
}
impl Default for Brush {
    fn default() -> Self {
        Self {
            radius: 24.,
            softness: 0.2,
            tool: Tool::Erase,
        }
    }
}

pub struct Editor {
    original: RgbaImage,
    mask: GrayImage,
    undo: VecDeque<GrayImage>,
    redo: Vec<GrayImage>,
    last: Option<[f32; 2]>,
    limit: usize,
    lost_base: bool,
}

impl Editor {
    pub fn new(original: RgbaImage, cutout: &RgbaImage) -> Result<Self> {
        ensure!(
            original.dimensions() == cutout.dimensions(),
            "Original dimensions changed; cannot edit safely"
        );
        ensure!(
            original
                .pixels()
                .zip(cutout.pixels())
                .all(|(a, b)| a.0[..3] == b.0[..3] && b[3] <= a[3]),
            "Original pixels differ from the saved cutout"
        );
        let mask = GrayImage::from_fn(original.width(), original.height(), |x, y| {
            Luma([cutout.get_pixel(x, y)[3]])
        });
        let limit = ((96 * 1024 * 1024) / mask.as_raw().len().max(1)).clamp(1, 32);
        Ok(Self {
            original,
            mask,
            limit,
            lost_base: false,
            undo: VecDeque::new(),
            redo: Vec::new(),
            last: None,
        })
    }
    pub fn original(&self) -> &RgbaImage {
        &self.original
    }
    pub fn mask(&self) -> &GrayImage {
        &self.mask
    }
    pub fn cutout(&self) -> RgbaImage {
        let mut result = self.original.clone();
        for (p, m) in result.pixels_mut().zip(self.mask.pixels()) {
            p[3] = m[0]
        }
        result
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn has_changes(&self) -> bool {
        self.can_undo() || self.lost_base
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) {
        self.finish();
        if let Some(old) = self.undo.pop_back() {
            self.redo.push(std::mem::replace(&mut self.mask, old));
        }
    }
    pub fn redo(&mut self) {
        self.finish();
        if let Some(next) = self.redo.pop() {
            self.undo.push_back(std::mem::replace(&mut self.mask, next));
        }
    }
    pub fn finish(&mut self) {
        self.last = None;
    }
    fn remember(&mut self, previous: GrayImage) {
        self.redo.clear();
        if self.undo.len() >= self.limit {
            self.undo.pop_front();
            self.lost_base = true;
        }
        self.undo.push_back(previous);
    }

    /// Manually remove only the piece under a click. Even the faintest
    /// diagonal connection counts. Nothing is selected by size or position.
    pub fn erase_piece(&mut self, x: u32, y: u32) -> Result<usize> {
        self.finish();
        let (w, h) = self.mask.dimensions();
        if x >= w || y >= h || self.mask[(x, y)][0] == 0 {
            return Ok(0);
        }
        let mut next = self.mask.clone();
        // Clear complete runs as we discover them. This avoids pushing a
        // coordinate for every pixel in a high-resolution product photo.
        let mut spans = Vec::new();
        let mut removed = 0usize;
        let mut clear = |x: u32, y: u32, image: &mut GrayImage| {
            let mut left = x;
            while left > 0 && image[(left - 1, y)][0] != 0 {
                left -= 1;
            }
            let mut end = left;
            while end < w && image[(end, y)][0] != 0 {
                image[(end, y)][0] = 0;
                end += 1;
            }
            removed += (end - left) as usize;
            (left, end, y)
        };
        spans.push(clear(x, y, &mut next));
        while let Some((left, end, row)) = spans.pop() {
            for adjacent in [row.wrapping_sub(1), row + 1] {
                if adjacent >= h {
                    continue;
                }
                let mut at = left.saturating_sub(1);
                while at < (end + 1).min(w) {
                    if next[(at, adjacent)][0] == 0 {
                        at += 1;
                        continue;
                    }
                    ensure!(
                        spans.len() < 1_000_000,
                        "This outline is too complex. Use the erase brush."
                    );
                    let span = clear(at, adjacent, &mut next);
                    at = span.1;
                    spans.push(span);
                }
            }
        }
        ensure!(
            next.as_raw().iter().any(|&v| v != 0),
            "The entire mask is connected. Separate the unwanted area with the erase brush first."
        );
        let previous = std::mem::replace(&mut self.mask, next);
        self.remember(previous);
        Ok(removed)
    }

    pub fn paint(&mut self, to: [f32; 2], brush: &Brush) {
        if !to.iter().all(|v| v.is_finite())
            || !brush.radius.is_finite()
            || !brush.softness.is_finite()
        {
            return;
        }
        let r = brush.radius.clamp(0.5, 1024.);
        let to = [
            to[0].clamp(0., self.mask.width() as f32),
            to[1].clamp(0., self.mask.height() as f32),
        ];
        let from = self.last.unwrap_or_else(|| {
            self.remember(self.mask.clone());
            to
        });
        self.last = Some(to);
        let dx = to[0] - from[0];
        let dy = to[1] - from[1];
        let steps = ((dx.hypot(dy) / (r * 0.45).max(0.5)).ceil() as u32).max(1);
        let feather = brush.softness.clamp(0., 1.) * r;
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let (cx, cy) = (from[0] + dx * t, from[1] + dy * t);
            let ymax = ((cy + r).ceil() as u32).min(self.mask.height());
            let xmax = ((cx + r).ceil() as u32).min(self.mask.width());
            for y in (cy - r) as u32..ymax {
                for x in (cx - r) as u32..xmax {
                    let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
                    if d > r {
                        continue;
                    }
                    let k = if feather < 0.001 {
                        1.
                    } else {
                        ((r - d) / feather).clamp(0., 1.)
                    };
                    let max = self.original.get_pixel(x, y)[3] as f32;
                    let a = &mut self.mask.get_pixel_mut(x, y)[0];
                    *a = match brush.tool {
                        Tool::Restore => (*a).max((max * k).round() as u8),
                        Tool::Erase => (*a).min((max * (1. - k)).round() as u8),
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_removal_is_reversible_and_only_follows_the_chosen_piece() {
        let mut im = RgbaImage::from_pixel(11, 6, image::Rgba([85, 10, 9, 0]));
        for (x, y, a) in [
            (0, 0, 255),
            (1, 1, 1),
            (2, 2, 80),
            (3, 2, 255),
            (4, 2, 255),
            (2, 3, 255),
            (4, 3, 255),
            (9, 4, 122),
            (10, 5, 255),
        ] {
            im[(x, y)][3] = a;
        }
        let mut editor = Editor::new(im.clone(), &im).unwrap();
        for (x, y) in [(2, 0), (11, 1), (1, 6)] {
            assert_eq!(editor.erase_piece(x, y).unwrap(), 0);
        }
        assert!(!editor.can_undo());
        assert_eq!(editor.erase_piece(3, 2).unwrap(), 7);
        let result = editor.cutout();
        assert_eq!(result[(9, 4)][3], 122);
        assert_eq!(result[(10, 5)][3], 255);
        assert_eq!(result.pixels().filter(|p| p[3] != 0).count(), 2);
        assert!(editor.erase_piece(10, 5).is_err());
        assert_eq!(editor.cutout(), result);
        editor.undo();
        assert_eq!(editor.cutout(), im);
        editor.redo();
        assert_eq!(editor.cutout(), result);
        assert_eq!(editor.original(), &im);
    }
    #[test]
    fn reaching_the_undo_limit_still_warns_before_discarding_changes() {
        let im = RgbaImage::from_pixel(20, 20, image::Rgba([255; 4]));
        let mut e = Editor::new(im.clone(), &im).unwrap();
        e.limit = 1;
        let brush = Brush {
            radius: 1.,
            ..Brush::default()
        };
        e.paint([5.5, 5.5], &brush);
        e.finish();
        e.undo();
        assert!(!e.has_changes());
        e.redo();
        e.paint([14.5, 14.5], &brush);
        e.finish();
        e.undo();
        assert!(!e.can_undo() && e.has_changes());
        assert_eq!(e.mask()[(5, 5)][0], 0);
        assert_eq!(e.mask()[(14, 14)][0], 255);
    }

    #[test]
    fn a_stroke_has_no_gaps_and_undo_keeps_source_alpha() {
        let original = RgbaImage::from_pixel(100, 30, image::Rgba([17, 40, 200, 116]));
        let mut edit = Editor::new(original.clone(), &original).unwrap();
        let mut brush = Brush {
            radius: 3.,
            softness: 0.,
            tool: Tool::Erase,
        };
        edit.paint([0.5, 1.5], &brush);
        edit.paint([99.5, 1.5], &brush);
        edit.finish();
        assert!(edit.mask().rows().nth(1).unwrap().all(|p| p[0] == 0));
        assert_eq!(edit.cutout().get_pixel(43, 2).0, [17, 40, 200, 0]);
        edit.undo();
        assert_eq!(edit.cutout(), original);
        edit.redo();
        assert_eq!(edit.mask().get_pixel(43, 2)[0], 0);
        brush.tool = Tool::Restore;
        edit.paint([43.5, 2.5], &brush);
        edit.finish();
        assert_eq!(edit.cutout().get_pixel(43, 2)[3], 116);
        assert_eq!(edit.original(), &original);
    }
}
