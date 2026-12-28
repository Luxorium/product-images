mod discarded;
mod faded;
use crate::preset::{Format, Preset, Upscale};
use anyhow::{Context, Result, bail, ensure};
use image::{
    DynamicImage, GrayImage, ImageBuffer, ImageDecoder, ImageEncoder, ImageFormat, ImageReader,
    Rgba, RgbaImage,
    imageops::{self, FilterType},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufReader, Cursor, Read, Write},
    path::Path,
};

pub const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "gif"];
pub const MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;

/// Half-open rectangle in original, EXIF-oriented pixels. Every nonzero component counts.
pub fn bounds(image: &RgbaImage) -> Option<[u32; 4]> {
    let (mut x0, mut y0) = image.dimensions();
    let (mut x1, mut y1) = (0, 0);
    for (x, y, p) in image.enumerate_pixels() {
        if p[3] != 0 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x0 < x1).then_some([x0, y0, x1, y1])
}

pub fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    ensure!(
        bytes.len() as u64 <= MAX_INPUT_BYTES,
        "Input exceeds 256 MiB"
    );
    let reader = ImageReader::new(BufReader::new(Cursor::new(bytes))).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w > 0 && h > 0 && w.max(h) <= 32768 && u64::from(w) * u64::from(h) <= 64_000_000,
        "Input {}×{} exceeds the 64 megapixel or 32768 px limit",
        w,
        h
    );
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Hash checks and decoding must operate on the very same bytes. Bound the
/// read even if a file grows while it is being inspected.
pub(crate) fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.is_file(), "Expected an image file: {}", path.display());
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_INPUT_BYTES,
        "Input exceeds 256 MiB"
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_INPUT_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_INPUT_BYTES,
        "Input exceeds 256 MiB"
    );
    Ok(bytes)
}

pub fn read_image(path: &Path) -> Result<DynamicImage> {
    decode(&read_bytes(path)?)
}

/// Native RGB is copied verbatim. A prediction cannot make a transparent area more opaque.
pub fn apply_mask(image: &mut RgbaImage, mask: &GrayImage) -> Result<()> {
    ensure!(
        image.dimensions() == mask.dimensions(),
        "Mask must match the oriented image dimensions"
    );
    for (p, m) in image.pixels_mut().zip(mask.pixels()) {
        p[3] = p[3].min(m[0]);
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Geometry {
    pub original: [u32; 2],
    pub trimmed: [u32; 2],
    pub subject: [u32; 2],
    pub offset: [u32; 2],
    pub canvas: [u32; 2],
    pub scale: f64,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_issues: Vec<MaskIssue>,
}

/// Review hints only. No component, including a faint one, is removed by these checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskIssue {
    SourceEdge,
    StrayPixels,
    SoftMask,
    Sparse,
    ComplexOutline,
    DiscardedRegion,
    FadedEdge,
}
impl MaskIssue {
    fn text(self) -> &'static str {
        match self {
            Self::SourceEdge => {
                "Mask touches the edge of the source. Check for clipping or leftover background."
            }
            Self::StrayPixels => {
                "A few pixels extend the crop. Check for stray marks, shadows or reflections."
            }
            Self::SoftMask => {
                "Large translucent area. Check glass, faint detail and leftover shadows."
            }
            Self::Sparse => {
                "Little of the image is visible. Check for missing items or distant specks."
            }
            Self::ComplexOutline => {
                "Unusually complex outline. Check gaps, props and product groups."
            }
            Self::DiscardedRegion => {
                "A large area was removed against a plain background. Compare the original for a missing product or box."
            }
            Self::FadedEdge => {
                "Part of a broad edge fades into the background. Check the top and sides of the packaging."
            }
        }
    }
}

impl Geometry {
    /// Measure the unscaled, oriented cutout. Compare each alpha-bound edge with
    /// the edge after ignoring at most 0.1% of solid pixels on that side. Marginal
    /// counts include every object, so a second bottle need not be connected.
    pub fn check_mask(&mut self, mask: &RgbaImage, predicted: bool) {
        let Some([left, top, right, bottom]) = bounds(mask) else {
            return;
        };
        let [w, h] = [right - left, bottom - top];
        let mut flag = |issue: MaskIssue| {
            if !self.mask_issues.contains(&issue) {
                self.mask_issues.push(issue);
                self.warnings.push(issue.text().to_owned());
            }
        };
        if predicted && (left == 0 || top == 0 || right == mask.width() || bottom == mask.height())
        {
            flag(MaskIssue::SourceEdge);
        }
        let mut cols = vec![0u32; w as usize];
        let mut rows = vec![0u32; h as usize];
        let mut core = 0u64;
        let mut soft = 0u64;
        let mut contour = 0u64;
        let mut previous = vec![0u8; w as usize];
        for (y, row) in rows.iter_mut().enumerate() {
            let mut last = 0u8;
            for (x, col) in cols.iter_mut().enumerate() {
                let a = mask.get_pixel(left + x as u32, top + y as u32)[3];
                if a >= 128 {
                    *row += 1;
                    *col += 1;
                    core += 1;
                }
                if (20..235).contains(&a) {
                    soft += 1
                }
                contour += u64::from(a.abs_diff(last)) + u64::from(a.abs_diff(previous[x]));
                previous[x] = a;
                last = a;
            }
            contour += u64::from(last);
        }
        contour += previous.into_iter().map(u64::from).sum::<u64>();
        let longest = w.max(h);
        let fringe = |v: &[u32]| {
            let guard = (longest * 4 / 100).max(5) as usize;
            if guard >= v.len() {
                return false;
            }
            let thin = |i: &[u32]| i.iter().copied().map(u64::from).sum::<u64>() * 1000 <= core;
            thin(&v[..guard]) || thin(&v[v.len() - guard..])
        };
        if core > 0 && (fringe(&cols) || fringe(&rows)) {
            flag(MaskIssue::StrayPixels);
        }
        if core == 0 || (soft * 1000 > core * 85 && (longest >= 160 || soft * 4 > core)) {
            flag(MaskIssue::SoftMask);
        }
        if core * 6 < u64::from(w) * u64::from(h)
            || (predicted && core * 140 < u64::from(mask.width()) * u64::from(mask.height()))
        {
            flag(MaskIssue::Sparse);
        }
        if contour > 5 * 255 * (u64::from(w) + u64::from(h)) {
            flag(MaskIssue::ComplexOutline);
        }
        if predicted && discarded::possible_omission(mask) {
            flag(MaskIssue::DiscardedRegion);
        }
        if predicted && core > 0 && faded::possible_fade(mask, [left, top], &cols, &rows, core) {
            flag(MaskIssue::FadedEdge);
        }
    }
}

/// Resample premultiplied color to avoid bleeding the old background into glass or soft edges.
fn resize(source: &RgbaImage, [w, h]: [u32; 2]) -> RgbaImage {
    if source.dimensions() == (w, h) {
        return source.clone();
    }
    let premult: ImageBuffer<Rgba<u16>, Vec<u16>> =
        ImageBuffer::from_fn(source.width(), source.height(), |x, y| {
            let [r, g, b, a] = source.get_pixel(x, y).0.map(u16::from);
            Rgba([r * a, g * a, b * a, 255 * a])
        });
    let scaled = imageops::resize(&premult, w, h, FilterType::Lanczos3);
    RgbaImage::from_fn(w, h, |x, y| {
        let [r, g, b, a] = scaled.get_pixel(x, y).0.map(u32::from);
        let alpha = ((a + 127) / 255).min(255) as u8;
        if alpha == 0 {
            return Rgba([0; 4]);
        }
        let unpremultiply = |v: u32| ((v * 255 + a / 2) / a).min(255) as u8;
        Rgba([unpremultiply(r), unpremultiply(g), unpremultiply(b), alpha])
    })
}

fn fit([w, h]: [u32; 2], [tw, th]: [u32; 2]) -> [u32; 2] {
    let (w, h, tw, th) = (w as u64, h as u64, tw as u64, th as u64);
    if tw * h <= th * w {
        [tw as u32, ((h * tw + w / 2) / w).max(1) as u32]
    } else {
        [((w * th + h / 2) / h).max(1) as u32, th as u32]
    }
}

fn target(trimmed: [u32; 2], p: &Preset) -> Result<([u32; 2], Vec<String>)> {
    let mut limits = p.bounds()?;
    let mut warnings = Vec::new();
    let requested = fit(trimmed, limits);
    let longest = |[x, y]: [u32; 2]| x.max(y);
    let scale = longest(requested) as f64 / longest(trimmed) as f64;
    let excessive = u64::from(longest(requested)) * 100
        > u64::from(longest(trimmed)) * (100 + u64::from(p.limit_percent));
    let warn = format!(
        "{} px subject needs {:.1}% enlargement (limit {}%)",
        longest(trimmed),
        (scale - 1.) * 100.,
        p.limit_percent
    );
    match p.upscale {
        Upscale::Hold if excessive => bail!("{warn}; held for a higher-resolution source"),
        Upscale::Warn if excessive => warnings.push(warn),
        Upscale::Never if scale > 1. => {
            limits = trimmed;
            warnings.push("Kept native size; upscaling disabled".into());
        }
        _ => {}
    }
    Ok((limits, warnings))
}

fn offset(p: &Preset, [sw, sh]: [u32; 2]) -> [u32; 2] {
    [
        p.horizontal.offset(p.canvas[0] - sw, p.margin),
        p.vertical.offset(p.canvas[1] - sh, p.margin),
    ]
}

/// Layout before resampling. The native renderer may refit a vanishing faint edge.
#[cfg(feature = "desktop")]
pub(crate) fn placement(trimmed: [u32; 2], p: &Preset) -> Result<([u32; 2], [u32; 2])> {
    ensure!(!trimmed.contains(&0), "Empty subject");
    let subject = fit(trimmed, target(trimmed, p)?.0);
    Ok((offset(p, subject), subject))
}

pub fn normalize(cutout: &RgbaImage, p: &Preset) -> Result<(RgbaImage, Geometry)> {
    let [l, t, r, b] = bounds(cutout).context("Empty subject: the entire mask is transparent")?;
    let trimmed = [r - l, b - t];
    let (limits, warnings) = target(trimmed, p)?;
    let mut crop = imageops::crop_imm(cutout, l, t, trimmed[0], trimmed[1]).to_image();
    // A very faint boundary can vanish after quantization. Verify the actual alpha
    // rectangle and refit, without deleting islands or thresholding real glass.
    let mut passes = 0;
    let fitted = loop {
        let [w, h] = fit([crop.width(), crop.height()], limits);
        let image = resize(&crop, [w, h]);
        let [x, y, x1, y1] = bounds(&image).context("All alpha disappeared when resizing")?;
        if [x, y, x1, y1] == [0, 0, w, h] {
            break image;
        }
        passes += 1;
        ensure!(passes < 4, "Unstable faint edges; review the mask");
        crop = imageops::crop_imm(&image, x, y, x1 - x, y1 - y).to_image();
    };
    let (sw, sh) = fitted.dimensions();
    let [cw, ch] = p.canvas;
    let [x, y] = offset(p, [sw, sh]);
    let mut canvas = RgbaImage::new(cw, ch);
    // Copy, don't blend twice: alpha is already in the fitted pixels.
    imageops::replace(&mut canvas, &fitted, x.into(), y.into());
    if let Some(color) = p.background {
        for pixel in canvas.pixels_mut() {
            let a = pixel[3] as u32;
            for i in 0..3 {
                pixel[i] = ((pixel[i] as u32 * a + color[i] as u32 * (255 - a) + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
    }
    Ok((
        canvas,
        Geometry {
            original: [cutout.width(), cutout.height()],
            trimmed,
            subject: [sw, sh],
            offset: [x, y],
            canvas: p.canvas,
            scale: sw.max(sh) as f64 / trimmed[0].max(trimmed[1]) as f64,
            warnings,
            mask_issues: Vec::new(),
        },
    ))
}

pub fn encode(image: &RgbaImage, format: Format, quality: u8, w: impl Write) -> Result<()> {
    let (width, height) = image.dimensions();
    match format {
        Format::Png => image::codecs::png::PngEncoder::new(w).write_image(
            image,
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )?,
        Format::Webp => image::codecs::webp::WebPEncoder::new_lossless(w).write_image(
            image,
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )?,
        Format::Jpeg => {
            let bytes: Vec<u8> = image
                .pixels()
                .flat_map(|p| [p.0[0], p.0[1], p.0[2]])
                .collect();
            image::codecs::jpeg::JpegEncoder::new_with_quality(w, quality).write_image(
                &bytes,
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )?;
        }
    }
    Ok(())
}

pub fn read_mask(path: &Path, expected: (u32, u32)) -> Result<GrayImage> {
    ensure!(
        image::ImageReader::open(path)?
            .with_guessed_format()?
            .format()
            == Some(ImageFormat::Png),
        "The adapter must return a PNG mask or RGBA cutout"
    );
    let im = read_image(path)?;
    ensure!(
        im.width() == expected.0 && im.height() == expected.1,
        "Adapter mask dimensions do not match input"
    );
    if im.color().has_alpha() {
        let rgba = im.into_rgba8();
        Ok(GrayImage::from_fn(expected.0, expected.1, |x, y| {
            image::Luma([rgba.get_pixel(x, y)[3]])
        }))
    } else if im.color().channel_count() == 1 {
        Ok(im.into_luma8())
    } else {
        bail!("Adapter output needs one gray channel or an alpha channel")
    }
}
