//! Non-destructive mask painting. Coordinates and radii are in oriented source pixels.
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
    pub fn paint(&mut self, to: [f32; 2], brush: &Brush) {
        if !to.iter().all(|v| v.is_finite()) || !brush.radius.is_finite() {
            return;
        }
        let r = brush.radius.clamp(0.5, 1024.);
        let to = [
            to[0].clamp(0., self.mask.width() as f32),
            to[1].clamp(0., self.mask.height() as f32),
        ];
        let from = self.last.unwrap_or_else(|| {
            self.redo.clear();
            if self.undo.len() >= self.limit {
                self.undo.pop_front();
            }
            self.undo.push_back(self.mask.clone());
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
