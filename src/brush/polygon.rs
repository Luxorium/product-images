//! Native-resolution, antialiased outlines for straight edges and connected props.
use super::Editor;
use anyhow::{Result, ensure};

pub const MAX_POINTS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Erase,
    Restore,
    Keep,
}

/// Intersect a horizontal line with the closed outline. The half-open edge
/// rule counts shared vertices once. Even-odd filling supports concave shapes.
fn spans(points: &[[f32; 2]], y: f64, xs: &mut Vec<f64>) {
    xs.clear();
    let [mut x0, mut y0] = points[points.len() - 1].map(f64::from);
    for point in points {
        let [x1, y1] = point.map(f64::from);
        if (y0 > y) != (y1 > y) {
            xs.push(x0 + (y - y0) / (y1 - y0) * (x1 - x0));
        }
        (x0, y0) = (x1, y1);
    }
    xs.sort_unstable_by(f64::total_cmp);
}

impl Editor {
    /// Apply a user-drawn polygon as one reversible edit. Keep clips the
    /// current mask. Restore can only reveal pixels that the original had.
    pub fn polygon(&mut self, points: &[[f32; 2]], action: Region) -> Result<usize> {
        self.finish();
        ensure!(
            (3..=MAX_POINTS).contains(&points.len()),
            "An outline needs 3 to {MAX_POINTS} points."
        );
        let (w, h) = self.mask.dimensions();
        ensure!(
            points
                .iter()
                .all(|[x, y]| (0.0..=w as f32).contains(x) && (0.0..=h as f32).contains(y)),
            "Points must be inside the photo."
        );
        let first = points.iter().map(|p| p[1] as u32).min().unwrap();
        let end = points.iter().map(|p| p[1].ceil() as u32).max().unwrap();
        let mut next = self.mask.clone();
        let mut xs = Vec::with_capacity(points.len());
        let mut covered = vec![0.0f32; w as usize];
        let mut changed = 0;
        let mut area = 0.0f64;
        let rows = if action == Region::Keep {
            0..h
        } else {
            first..end
        };
        for y in rows {
            covered.fill(0.0);
            // Integrate the horizontal span exactly at four heights per pixel.
            // Use one scanline of working memory regardless of the photo size.
            if (first..end).contains(&y) {
                for sample in [0.125, 0.375, 0.625, 0.875] {
                    spans(points, f64::from(y) + sample, &mut xs);
                    let (pairs, remainder) = xs.as_chunks::<2>();
                    debug_assert!(remainder.is_empty());
                    for &[start, end] in pairs {
                        let left = start.clamp(0., w.into());
                        let right = end.clamp(0., w.into());
                        area += (right - left) * 0.25;
                        let begin = left as usize;
                        let stop = right.ceil() as usize;
                        for (offset, amount) in covered[begin..stop].iter_mut().enumerate() {
                            let x = (begin + offset) as f64;
                            *amount += ((right.min(x + 1.) - left.max(x)) * 0.25) as f32;
                        }
                    }
                }
            }
            for (x, &fraction) in covered.iter().enumerate() {
                let at = (x as u32, y);
                let prior = next[at][0];
                if (action == Region::Keep && fraction >= 1.)
                    || (action != Region::Keep && fraction <= 0.)
                {
                    continue;
                }
                let target = match action {
                    Region::Erase => 0,
                    Region::Restore => self.original[at][3],
                    Region::Keep => prior,
                };
                let base = if action == Region::Keep { 0 } else { prior };
                let a = f32::from(base);
                let value = a + (f32::from(target) - a) * fraction.clamp(0., 1.);
                let value = value.round() as u8;
                if prior != value {
                    next[at][0] = value;
                    changed += 1;
                }
            }
        }
        ensure!(
            area >= 0.5,
            "Draw a larger outline around the area to change."
        );
        if changed > 0 {
            ensure!(
                next.as_raw().iter().any(|&a| a != 0),
                "This would remove the entire product. Adjust your outline."
            );
            let previous = std::mem::replace(&mut self.mask, next);
            self.remember(previous);
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn a_concave_outline_erases_and_restores_with_one_undo_per_action() {
        let src = RgbaImage::from_fn(8, 6, |x, y| Rgba([21, 83, 120, (x * 25 + y) as u8]));
        let mut edit = Editor::new(src.clone(), &src).unwrap();
        let points = [[1., 1.], [7., 1.], [7., 3.], [3., 3.], [3., 5.], [1., 5.]];
        assert_eq!(edit.polygon(&points, Region::Erase).unwrap(), 16);
        let erased = edit.cutout();
        for (x, y, p) in src.enumerate_pixels() {
            let inside = (1..7).contains(&x) && (1..5).contains(&y) && (x < 3 || y < 3);
            assert_eq!(erased[(x, y)][3], if inside { 0 } else { p[3] });
            assert_eq!(erased[(x, y)].0[..3], p.0[..3]);
        }
        edit.undo();
        assert_eq!(edit.cutout(), src);
        assert!(!edit.has_changes());
        edit.redo();
        assert_eq!(edit.cutout(), erased);
        assert_eq!(edit.polygon(&points, Region::Restore).unwrap(), 16);
        assert_eq!(edit.cutout(), src);
        edit.undo();
        assert_eq!(edit.cutout(), erased);
        assert_eq!(edit.original(), &src);
    }

    #[test]
    fn clipping_intersects_existing_alpha_and_softens_diagonals() {
        let src = RgbaImage::from_pixel(5, 5, Rgba([5, 8, 80, 255]));
        let mut mask = src.clone();
        mask[(0, 1)][3] = 0;
        mask[(1, 1)][3] = 82;
        let mut edit = Editor::new(src, &mask).unwrap();
        let triangle = [[0., 0.], [0., 5.], [5., 0.]];
        edit.polygon(&triangle, Region::Keep).unwrap();
        for (x, y, p) in edit.cutout().enumerate_pixels() {
            assert_eq!(
                p[3],
                match x + y {
                    0..=3 => mask[(x, y)][3],
                    4 => 128,
                    _ => 0,
                }
            );
        }
        edit.undo();
        assert_eq!(edit.cutout(), mask);
        edit.polygon(&[[0., 0.], [5., 0.], [5., 5.], [0., 5.]], Region::Restore)
            .unwrap();
        assert_eq!(&edit.cutout(), edit.original());
    }

    #[test]
    fn invalid_empty_and_unchanged_regions_leave_the_history_intact() {
        let src = RgbaImage::from_pixel(5, 5, Rgba([45, 65, 38, 130]));
        let mut edit = Editor::new(src.clone(), &src).unwrap();
        let all = [[0., 0.], [5., 0.], [5., 5.], [0., 5.]];
        assert_eq!(edit.polygon(&all, Region::Keep).unwrap(), 0);
        assert!(edit.polygon(&all, Region::Erase).is_err());
        assert!(edit.polygon(&all[..2], Region::Restore).is_err());
        assert!(edit.polygon(&[[1., 3.]; 3], Region::Keep).is_err());
        assert!(edit.polygon(&[[f32::NAN, 1.]; 3], Region::Erase).is_err());
        assert!(
            edit.polygon(&[[1., 1.]; MAX_POINTS + 1], Region::Keep)
                .is_err()
        );
        assert!(!edit.has_changes());
        assert_eq!(edit.cutout(), src);
    }
}
