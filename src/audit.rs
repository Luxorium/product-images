//! Observable standards checks. A passing geometry check cannot guarantee a good mask.
use crate::{
    imaging,
    preset::{Anchor, Format, Preset, Size, Upscale},
};
use anyhow::Result;
use image::{DynamicImage, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Meets,
    NeedsWork,
    Review,
}
impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Meets => "Meets standard",
            Self::NeedsWork => "Needs processing",
            Self::Review => "Check manually",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Inspection {
    pub dimensions: [u32; 2],
    pub format: String,
    pub bounds: Option<[u32; 4]>,
    pub transparency: bool,
    pub solid: Option<[u8; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Audit {
    pub status: Status,
    pub reasons: Vec<String>,
}

impl Inspection {
    pub fn read(path: &Path, background: Option<[u8; 3]>) -> Result<(Self, DynamicImage)> {
        Self::inspect(&imaging::read_bytes(path)?, background)
    }
    pub fn read_pinned(path: &Path, background: Option<[u8; 3]>) -> Result<(Self, String)> {
        let bytes = imaging::read_bytes(path)?;
        let info = Self::inspect(&bytes, background)?.0;
        Ok((info, crate::hub::hex(&bytes)))
    }
    fn inspect(bytes: &[u8], background: Option<[u8; 3]>) -> Result<(Self, DynamicImage)> {
        let format = image::guess_format(bytes)?;
        let photo = imaging::decode(bytes)?.into_rgba8();
        let result = Self::measure(&photo, format, background);
        Ok((result, DynamicImage::ImageRgba8(photo)))
    }
    pub fn measure(image: &RgbaImage, format: ImageFormat, background: Option<[u8; 3]>) -> Self {
        let (w, h) = image.dimensions();
        let transparency = image.pixels().any(|p| p[3] != 255);
        let solid = if transparency { None } else { background };
        let bounds = if let Some(bg) = solid {
            let mut box_ = [w, h, 0, 0];
            for (x, y, p) in image.enumerate_pixels() {
                if p.0[..3] != bg {
                    box_[0] = box_[0].min(x);
                    box_[1] = box_[1].min(y);
                    box_[2] = box_[2].max(x + 1);
                    box_[3] = box_[3].max(y + 1);
                }
            }
            (box_[0] < box_[2]).then_some(box_)
        } else {
            imaging::bounds(image)
        };
        let format = match format {
            ImageFormat::Png => "png",
            ImageFormat::WebP => "webp",
            ImageFormat::Jpeg => "jpg",
            _ => format.extensions_str().first().copied().unwrap_or("other"),
        }
        .to_string();
        Self {
            dimensions: [w, h],
            format,
            bounds,
            transparency,
            solid,
        }
    }
    pub fn compare(&self, p: &Preset) -> Result<Audit> {
        let limits = p.bounds()?;
        let mut reasons = Vec::new();
        let [w, h] = self.dimensions;
        if self.dimensions != p.canvas {
            reasons.push(format!(
                "Canvas {w}×{h}; expected {}×{}",
                p.canvas[0], p.canvas[1]
            ));
        }
        if self.format != p.format.suffix() {
            reasons.push(format!("{} instead of {}", self.format, p.format.suffix()));
        }
        if self.transparency != p.background.is_none() {
            reasons.push(
                if self.transparency {
                    "Solid background required"
                } else {
                    "Background is opaque"
                }
                .into(),
            );
        }
        if !reasons.is_empty() {
            return Ok(Audit {
                status: Status::NeedsWork,
                reasons,
            });
        }
        if p.background.is_some() && (p.format == Format::Jpeg || self.solid != p.background) {
            return Ok(Audit {
                status: Status::Review,
                reasons: vec![
                    "Cannot confirm the subject boundary on this solid background".into(),
                ],
            });
        }
        let Some([x, y, r, b]) = self.bounds else {
            return Ok(Audit {
                status: Status::Review,
                reasons: vec!["Empty subject".into()],
            });
        };
        let [sw, sh] = [r - x, b - y];
        if sw > limits[0]
            || sh > limits[1]
            || (p.upscale != Upscale::Never && sw != limits[0] && sh != limits[1])
        {
            reasons.push(format!(
                "Subject is {sw}×{sh}; expected {}",
                match p.subject {
                    Size::Longest(v) if w == h => format!("{v} px longest side"),
                    _ => format!("fit within {}×{}", limits[0], limits[1]),
                }
            ));
        }
        let aligned = |a: Anchor, start: u32, end: u32| match a {
            Anchor::Center => start.abs_diff(end) <= 1,
            Anchor::Start => start == p.margin,
            Anchor::End => end == p.margin,
        };
        if !aligned(p.horizontal, x, w - r) || !aligned(p.vertical, y, h - b) {
            reasons.push(format!(
                "Alignment differs: margins {x}, {y}, {}, {} px",
                w - r,
                h - b
            ));
        }
        if self.solid.is_some() {
            reasons.push("Opaque source: confirm the product edge visually".into());
            return Ok(Audit {
                status: Status::Review,
                reasons,
            });
        }
        Ok(Audit {
            status: if reasons.is_empty() {
                Status::Meets
            } else {
                Status::NeedsWork
            },
            reasons,
        })
    }
}
