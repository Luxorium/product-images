//! A partly erased carton face can account for very little of the total
//! mask but leave a wide, soft band along one edge. This is a review hint.
use image::RgbaImage;

const SIDE: u32 = 128;

pub(super) fn possible_fade(
    mask: &RgbaImage,
    [left, top]: [u32; 2],
    cols: &[u32],
    rows: &[u32],
    core: u64,
) -> bool {
    // Measure the solid bounds, independent of stray low-alpha pixels.
    let extent = |counts: &[u32]| {
        let first = counts.iter().position(|&x| x > 0)?;
        let last = counts.iter().rposition(|&x| x > 0)?;
        Some((first as u32, (last + 1 - first) as u32))
    };
    let (Some((x, w)), Some((y, h))) = (extent(cols), extent(rows)) else {
        return false;
    };
    // Avoid narrow bottles, sparse sets and small objects whose antialiasing
    // would occupy a substantial fraction of a side.
    if w.min(h) < SIDE || 2 * w.min(h) < w.max(h) || core * 20 < u64::from(w) * u64::from(h) * 17 {
        return false;
    }
    let sample = |i, length| (2 * i + 1) * length / (2 * SIDE);
    let alpha = |u, v| mask[(left + x + sample(u, w), top + y + sample(v, h))][3];
    let end = SIDE - 1;
    broad_edge(alpha)
        || broad_edge(|u, v| alpha(u, end - v))
        || broad_edge(|u, v| alpha(v, u))
        || broad_edge(|u, v| alpha(end - v, u))
}

fn broad_edge(alpha: impl Fn(u32, u32) -> u8) -> bool {
    let (mut near, mut soft, mut wide) = (0, 0, 0);
    for u in 0..SIDE {
        let mut start = None;
        let mut reaches_edge = false;
        for v in 0..SIDE / 4 {
            let a = alpha(u, v);
            if a >= 32 {
                start.get_or_insert(v);
            }
            if a >= 128 && v <= 12 {
                reaches_edge = true;
            }
            if a >= 224 {
                if reaches_edge {
                    let depth = v - start.unwrap_or(v);
                    near += 1;
                    soft += u32::from(depth >= 2);
                    wide += u32::from(depth >= 4);
                }
                break;
            }
        }
    }
    // Require either a gradual transition along half the edge or a
    // particularly deep one along at least three sixteenths of it.
    near >= 64 && (soft >= 64 || wide >= 24)
}

#[cfg(test)]
mod tests {
    use super::super::{MaskIssue, normalize};
    use crate::preset::Preset;
    use image::{Rgba, RgbaImage, imageops};

    #[test]
    fn check_all_edges_of_a_box_without_repairing_or_warning_on_original_alpha() {
        let mut photo = RgbaImage::from_fn(300, 260, |x, y| {
            let alpha = if (20..280).contains(&x) && (30..230).contains(&y) {
                255
            } else {
                0
            };
            Rgba([120, 115, 110, alpha])
        });
        let preset = Preset {
            canvas: [300, 300],
            subject: crate::preset::Size::Longest(260),
            ..Default::default()
        };
        let (_, mut g) = normalize(&photo, &preset).unwrap();
        let check = |g: &mut super::super::Geometry, im: &RgbaImage, inferred| {
            g.check_mask(im, inferred);
            g.mask_issues.contains(&MaskIssue::FadedEdge)
        };
        assert!(!check(&mut g, &photo, true));
        for y in 30..50 {
            for x in 100..180 {
                photo[(x, y)][3] = 135;
            }
        }
        photo[(3, 3)][3] = 6;
        assert!(!check(&mut g, &photo, false));
        for _ in 0..4 {
            let before = photo.clone();
            let mut current = g.clone();
            assert!(check(&mut current, &photo, true));
            assert!(check(&mut current, &photo, true));
            assert_eq!(
                current
                    .mask_issues
                    .iter()
                    .filter(|&&i| i == MaskIssue::FadedEdge)
                    .count(),
                1
            );
            assert_eq!(photo, before);
            photo = imageops::rotate90(&photo);
        }
    }
}
