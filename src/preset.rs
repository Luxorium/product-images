use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Png,
    Webp,
    Jpeg,
}

impl Format {
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Jpeg => "jpg",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Anchor {
    Start,
    Center,
    End,
}

impl Anchor {
    pub fn offset(self, space: u32, margin: u32) -> u32 {
        match self {
            Self::Start => margin,
            Self::Center => space / 2,
            Self::End => space - margin,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Upscale {
    /// Reach the requested size; report images enlarged beyond the warning limit.
    Warn,
    /// Leave smaller subjects at native size.
    Never,
    /// Hold images that require enlargement beyond the limit.
    Hold,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Size {
    Longest(u32),
    Percent(u32),
    Fit([u32; 2]),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preset {
    pub canvas: [u32; 2],
    pub subject: Size,
    pub margin: u32,
    pub horizontal: Anchor,
    pub vertical: Anchor,
    pub background: Option<[u8; 3]>,
    pub format: Format,
    pub quality: u8,
    pub upscale: Upscale,
    pub limit_percent: u32,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            canvas: [2000, 2000],
            subject: Size::Longest(1700),
            margin: 0,
            horizontal: Anchor::Center,
            vertical: Anchor::Center,
            background: None,
            format: Format::Png,
            quality: 92,
            upscale: Upscale::Warn,
            limit_percent: 10,
        }
    }
}

impl Preset {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("Reading {}", path.display()))?;
        let config: Self =
            serde_json::from_slice(&bytes).context("Invalid normalization preset")?;
        config.bounds()?;
        Ok(config)
    }

    /// Maximum space occupied by the complete group. The group is always scaled uniformly.
    pub fn bounds(&self) -> Result<[u32; 2]> {
        let [w, h] = self.canvas;
        ensure!(
            (1..=16384).contains(&w) && (1..=16384).contains(&h) && w * h <= 50_000_000,
            "Use a canvas of 1–16384 px per side and at most 50 megapixels"
        );
        ensure!(
            self.margin < w.min(h).div_ceil(2),
            "Margins consume the entire canvas"
        );
        ensure!(
            (1..=100).contains(&self.quality),
            "JPEG quality must be 1–100"
        );
        ensure!(
            self.format != Format::Jpeg || self.background.is_some(),
            "JPEG needs a solid background; choose a color or export PNG/WebP"
        );
        let available = [w - 2 * self.margin, h - 2 * self.margin];
        let bounds = match self.subject {
            Size::Longest(px) => {
                ensure!(
                    px > 0 && px <= available[0].max(available[1]),
                    "Longest side must fit within the available canvas"
                );
                available.map(|v| v.min(px))
            }
            Size::Percent(p) => {
                ensure!((1..=100).contains(&p), "Fill percentage must be 1–100");
                available.map(|v| ((v * p + 50) / 100).max(1))
            }
            Size::Fit([x, y]) => {
                ensure!(
                    x > 0 && y > 0 && x <= available[0] && y <= available[1],
                    "Subject area exceeds the available canvas"
                );
                [x, y]
            }
        };
        Ok(bounds)
    }
}

pub fn parse_dimensions(text: &str) -> Result<[u32; 2]> {
    let (w, h) = text
        .split_once(['x', 'X', '×'])
        .context("Use WIDTHxHEIGHT, e.g. 2000x2000")?;
    Ok([w.trim().parse()?, h.trim().parse()?])
}

pub fn parse_color(text: &str) -> Result<Option<[u8; 3]>> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("transparent") {
        return Ok(None);
    }
    if text.eq_ignore_ascii_case("white") {
        return Ok(Some([255; 3]));
    }
    if text.eq_ignore_ascii_case("black") {
        return Ok(Some([0; 3]));
    }
    let s = text.strip_prefix('#').unwrap_or(text);
    ensure!(
        s.len() == 6 && s.bytes().all(|c| c.is_ascii_hexdigit()),
        "Use transparent, white, black or a six-digit hex color"
    );
    Ok(Some([
        u8::from_str_radix(&s[..2], 16)?,
        u8::from_str_radix(&s[2..4], 16)?,
        u8::from_str_radix(&s[4..], 16)?,
    ]))
}
