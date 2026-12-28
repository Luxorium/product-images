//! Suggest a four-corner outline for an isolated carton on a plain backdrop.
//! Work on the original, including pixels the model missed. The caller must
//! show the proposed outline and ask the user what to do with it.
use super::Editor;
use image::{Rgba, RgbaImage};

struct Backdrop {
    color: [u8; 3],
    threshold: u8,
}

impl Backdrop {
    fn distance(&self, p: Rgba<u8>) -> u8 {
        if p[3] < 128 {
            return 0;
        }
        p[0].abs_diff(self.color[0])
            .max(p[1].abs_diff(self.color[1]))
            .max(p[2].abs_diff(self.color[2]))
    }

    fn estimate(photo: &RgbaImage) -> Option<Self> {
        let (w, h) = photo.dimensions();
        let mut edge = Vec::with_capacity(256);
        for i in 0..64 {
            let x = i * (w - 1) / 63;
            let y = i * (h - 1) / 63;
            for at in [(x, 0), (x, h - 1), (0, y), (w - 1, y)] {
                let p = photo[at];
                if p[3] == 255 {
                    edge.push(p);
                }
            }
        }
        if edge.len() < 224 {
            return None;
        }
        let color = std::array::from_fn(|channel: usize| {
            let mut v: Vec<_> = edge.iter().map(|p| p[channel]).collect();
            *v.select_nth_unstable(edge.len() / 2).1
        });
        let mut bg = Self {
            color,
            threshold: 0,
        };
        let mut distances: Vec<_> = edge.iter().map(|&p| bg.distance(p)).collect();
        let spread = *distances.select_nth_unstable(edge.len() * 9 / 10).1;
        if spread > 28 {
            return None;
        }
        bg.threshold = (spread + 24).max(32);
        Some(bg)
    }
}

// A side is represented by x = slope * y + intercept, or vice versa.
#[derive(Clone, Copy)]
struct Line {
    slope: f64,
    intercept: f64,
}

impl Line {
    fn fit(samples: &[(f64, f64)]) -> Option<Self> {
        if samples.len() < 10 {
            return None;
        }
        let n = samples.len() as f64;
        let a = samples.iter().map(|p| p.0).sum::<f64>() / n;
        let b = samples.iter().map(|p| p.1).sum::<f64>() / n;
        let num = samples.iter().map(|&(u, v)| (u - a) * (v - b)).sum::<f64>();
        let den = samples.iter().map(|&(u, _)| (u - a).powi(2)).sum::<f64>();
        let slope = num / den;
        (slope.abs() <= 0.45).then_some(Self {
            slope,
            intercept: b - slope * a,
        })
    }
    fn intersect(self, other: Self) -> [f32; 2] {
        let x = (self.intercept + self.slope * other.intercept) / (1. - self.slope * other.slope);
        [x as f32, (other.slope * x + other.intercept) as f32]
    }
}

/// Locate the sharp transition near each outside edge at source resolution.
/// Only the middle of a side participates so angled corners do not pull the
/// line inwards. Discard isolated bad samples, e.g. a reflection or a label.
fn side(
    spans: &[[u32; 2]],
    step: u32,
    end: usize,
    limit: u32,
    contrast: impl Fn(u32, u32) -> i32,
) -> Option<Line> {
    let mut samples = Vec::new();
    let margin = spans.len() / 5;
    for (i, span) in spans
        .iter()
        .enumerate()
        .take(spans.len() - margin)
        .skip(margin)
    {
        let center = span[end];
        let radius = step + 1;
        if center < radius + 1 || center + radius >= limit {
            continue;
        }
        let gradient = |v| {
            let delta = contrast(i as u32, v) - contrast(i as u32, v - 1);
            if end == 0 { delta } else { -delta }
        };
        let peak = (center - radius..=center + radius).max_by_key(|&v| gradient(v))?;
        if gradient(peak) < 12 || peak <= 1 || peak + 1 >= limit {
            continue;
        }
        // Ignore one- or two-level changes in a backdrop gradient. Otherwise
        // an exact hard edge can pick up a faint extra column of background.
        let [a, b, c] = [peak - 1, peak, peak + 1].map(|v| match gradient(v) {
            weight @ 3.. => f64::from(weight),
            _ => 0.,
        });
        let pos = peak as f64 + (c - a) / (a + b + c);
        samples.push(((i as u32 * step) as f64, pos));
    }
    let line = Line::fit(&samples)?;
    samples.retain(|&(u, v)| (line.slope * u + line.intercept - v).abs() <= 2.);
    if samples.len() * 4 < (spans.len() - 2 * margin) * 3 {
        return None;
    }
    Line::fit(&samples)
}

impl Editor {
    /// Click a contrasting part of a box. Returns native pixel coordinates,
    /// without changing the mask, the original, or the undo stack.
    pub fn trace_box(&self, x: u32, y: u32) -> Option<[[f32; 2]; 4]> {
        let im = self.original();
        let (w, h) = im.dimensions();
        if w.min(h) < 32 || x >= w || y >= h {
            return None;
        }
        let bg = Backdrop::estimate(im)?;
        // Flood just the clicked object on a bounded grid. The temporary
        // buffers are independent of the original's megapixel count.
        let step = w.max(h).div_ceil(768);
        let (cols, rows) = (w.div_ceil(step), h.div_ceil(step));
        let mut visited = vec![false; (cols * rows) as usize];
        let mut stack = vec![(x / step, y / step)];
        let mut horizontal = vec![[w, 0]; rows as usize];
        let mut vertical = vec![[h, 0]; cols as usize];
        let mut size = 0;
        while let Some((i, j)) = stack.pop() {
            if std::mem::replace(&mut visited[(j * cols + i) as usize], true) {
                continue;
            }
            let (u, v) = (i * step, j * step);
            if bg.distance(im[(u, v)]) < bg.threshold {
                continue;
            }
            if i == 0 || j == 0 || i + 1 == cols || j + 1 == rows {
                return None;
            }
            size += 1;
            for (span, t) in [
                (&mut horizontal[j as usize], u),
                (&mut vertical[i as usize], v),
            ] {
                span[0] = span[0].min(t);
                span[1] = span[1].max(t);
            }
            stack.extend([(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)]);
        }
        let extent = |spans: &[[u32; 2]]| {
            let first = spans.iter().position(|v| v[0] <= v[1])?;
            let last = spans.iter().rposition(|v| v[0] <= v[1])?;
            (last >= first + 16).then_some(first..last + 1)
        };
        let xs = extent(&vertical)?;
        let ys = extent(&horizontal)?;
        if size * 5 < 3 * xs.len() * ys.len() {
            return None;
        }
        let edge = |spans: &[[u32; 2]], range: std::ops::Range<usize>, end, across| {
            let base = range.start as u32 * step;
            let mut line = side(
                &spans[range],
                step,
                end,
                if across { w } else { h },
                |i, v| {
                    let fixed = base + i * step;
                    bg.distance(im[if across { (v, fixed) } else { (fixed, v) }]) as i32
                },
            )?;
            line.intercept -= line.slope * (base as f64 + 0.5);
            Some(line)
        };
        let left = edge(&horizontal, ys.clone(), 0, true)?;
        let right = edge(&horizontal, ys, 1, true)?;
        let top = edge(&vertical, xs.clone(), 0, false)?;
        let bottom = edge(&vertical, xs, 1, false)?;
        let corners = [
            left.intersect(top),
            right.intersect(top),
            right.intersect(bottom),
            left.intersect(bottom),
        ];
        if !corners
            .iter()
            .all(|&[u, v]| u > 0. && u < w as f32 && v > 0. && v < h as f32)
        {
            return None;
        }
        // Require a convex contour containing the click. A background click
        // or two crossing extrapolations should never yield an outline.
        for k in 0..4 {
            let [a, b] = corners[k];
            let [c, d] = corners[(k + 1) % 4];
            let cross = |u: f32, v: f32| (c - a) * (v - b) - (d - b) * (u - a);
            let [u, v] = corners[(k + 2) % 4];
            if cross(x as f32 + 0.5, y as f32 + 0.5) <= 0. || cross(u, v) <= 0. {
                return None;
            }
        }
        Some(corners)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::Region;

    fn carton(w: u32, h: u32, tint: u8) -> Editor {
        let mut image = RgbaImage::from_fn(w, h, |x, _| {
            let level = tint.saturating_add((14 * x / w) as u8);
            Rgba([level, level, level, 255])
        });
        for (x, y, p) in image.enumerate_pixels_mut() {
            if (w / 8..w / 2).contains(&x) && (h / 5..4 * h / 5).contains(&y) {
                *p = if (w / 4..3 * w / 8).contains(&x) && (h / 3..h / 2).contains(&y) {
                    Rgba([tint, tint, tint, 255])
                } else {
                    Rgba([120, 85, 26, 255])
                };
            } else if (3 * w / 4..w * 7 / 8).contains(&x) && (h / 4..3 * h / 4).contains(&y) {
                *p = Rgba([30, 86, 178, 255]);
            }
        }
        let mut output = image.clone();
        for (x, _, p) in output.enumerate_pixels_mut() {
            if x < 3 * w / 4 || !matches!(p[2], 178) {
                p[3] = 0
            }
        }
        Editor::new(image, &output).unwrap()
    }

    #[test]
    fn a_suggested_box_is_an_editable_outline_only() {
        for (w, h, bg) in [(256, 186, 0), (1245, 1937, 234), (2400, 260, 238)] {
            let mut e = carton(w, h, bg);
            let before = e.mask().clone();
            let corners = e.trace_box(w / 5, h / 2).unwrap();
            let ideal = [
                [w / 8, h / 5],
                [w / 2, h / 5],
                [w / 2, 4 * h / 5],
                [w / 8, 4 * h / 5],
            ];
            for (actual, want) in corners
                .into_iter()
                .flatten()
                .zip(ideal.into_iter().flatten())
            {
                assert!((actual - want as f32).abs() < 0.1, "{actual} vs {want}");
            }
            assert_eq!(e.mask(), &before);
            assert!(!e.has_changes());
            assert_eq!(
                e.polygon(&corners, Region::Restore).unwrap(),
                ((w / 2 - w / 8) * (4 * h / 5 - h / 5)) as usize
            );
            assert_eq!(e.mask()[(w / 3, h * 2 / 5)][0], 255);
            assert_eq!(e.mask()[(w * 4 / 5, h / 2)][0], 255);
            assert_eq!(e.mask()[(w * 2 / 3, h / 2)][0], 0);
            e.undo();
            assert_eq!(e.mask(), &before);
            assert!(e.can_redo());
            assert!(e.trace_box(0, 0).is_none());
            assert!(e.can_redo());
        }
    }

    #[test]
    fn angled_edges_are_fit_at_native_resolution() {
        let mut image = RgbaImage::from_pixel(640, 800, Rgba([255, 253, 251, 255]));
        for (x, y, p) in image.enumerate_pixels_mut() {
            if (100..700).contains(&y) && (80 + y / 10..480 - y / 10).contains(&x) {
                *p = Rgba([95, 36, 58, 255]);
            }
        }
        let e = Editor::new(image.clone(), &image).unwrap();
        let poly = e.trace_box(240, 488).unwrap();
        let expected = [[90., 100.], [470., 100.], [410., 700.], [150., 700.]];
        for (v, target) in poly
            .into_iter()
            .flatten()
            .zip(expected.into_iter().flatten())
        {
            assert!((v - target).abs() < 1.);
        }
    }

    #[test]
    fn ambiguous_regions_are_left_to_manual_tools() {
        let mut e = carton(200, 120, 226);
        for point in [(200, 0), (0, 120), (u32::MAX, u32::MAX), (1, 1), (61, 51)] {
            assert!(e.trace_box(point.0, point.1).is_none());
        }
        for mode in 0..4 {
            e.original = RgbaImage::from_fn(320, 320, |x, y| {
                let fg = match mode {
                    0 => (x as i32 - 160).pow(2) + (y as i32 - 160).pow(2) < 10000,
                    1 => (50..270).contains(&x) && y < 270,
                    2 => (155..165).contains(&x) && (155..165).contains(&y),
                    _ => x % 37 < 18 || y % 37 < 18,
                };
                if fg {
                    Rgba([180, 0, 127, 255])
                } else {
                    Rgba([255; 4])
                }
            });
            assert!(e.trace_box(160, 160).is_none(), "{mode}");
        }
        let small = RgbaImage::new(10, 10);
        assert!(
            Editor::new(small.clone(), &small)
                .unwrap()
                .trace_box(3, 3)
                .is_none()
        );
    }
}
