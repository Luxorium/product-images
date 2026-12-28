//! Look for a substantial object outside the prediction on a plain backdrop.
//! Inferred cutouts retain original RGB even under transparent pixels. The
//! colors in an imported PNG can be arbitrary there, so skip existing cutouts.
use image::{Rgba, RgbaImage};

const SIDE: usize = 96;
const AREA: usize = SIDE * SIDE;

pub(super) fn possible_omission(photo: &RgbaImage) -> bool {
    if photo.width().min(photo.height()) < SIDE as u32 {
        return false;
    }
    // Keep both memory and work independent of the original megapixel count.
    let sample =
        |i: usize, length: u32| (i * length as usize / SIDE + length as usize / (2 * SIDE)) as u32;
    let pixel = |x, y| *photo.get_pixel(sample(x, photo.width()), sample(y, photo.height()));
    let mut edge = Vec::with_capacity(4 * SIDE);
    for i in 0..SIDE {
        edge.extend([
            pixel(i, 0),
            pixel(i, SIDE - 1),
            pixel(0, i),
            pixel(SIDE - 1, i),
        ]);
    }
    let background: [u8; 3] = std::array::from_fn(|channel: usize| {
        let mut values: Vec<_> = edge.iter().map(|p| p[channel]).collect();
        *values.select_nth_unstable(2 * SIDE).1
    });
    let contrast = |p: Rgba<u8>| {
        p[0].abs_diff(background[0])
            .max(p[1].abs_diff(background[1]))
            .max(p[2].abs_diff(background[2]))
    };
    if edge.iter().filter(|&&p| contrast(p) <= 18).count() < 3 * SIDE {
        return false;
    }

    let mut foreground = 0usize;
    let mut near = vec![false; AREA];
    let mut candidates = vec![false; AREA];
    for (i, candidate) in candidates.iter_mut().enumerate() {
        let (x, y) = (i % SIDE, i / SIDE);
        let p = pixel(x, y);
        if p[3] >= 64 {
            foreground += 1;
            // Ignore transitions and thin fringes near the product outline.
            for row in y.saturating_sub(2)..=(y + 2).min(SIDE - 1) {
                near[row * SIDE + x.saturating_sub(2)..=row * SIDE + (x + 2).min(SIDE - 1)]
                    .fill(true);
            }
        } else {
            *candidate = contrast(p) >= 56;
        }
    }
    for (candidate, ignore) in candidates.iter_mut().zip(near) {
        *candidate &= !ignore;
    }
    let minimum = foreground.div_ceil(14).max(AREA / 36);
    large_region(&mut candidates, minimum)
}

fn large_region(grid: &mut [bool], minimum: usize) -> bool {
    let mut stack = Vec::new();
    for start in 0..AREA {
        if !std::mem::take(&mut grid[start]) {
            continue;
        }
        stack.push(start);
        let (mut left, mut top, mut right, mut bottom) = (SIDE, SIDE, 0, 0);
        let mut count = 0;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % SIDE, i / SIDE);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
            count += 1;
            for (inside, neighbor) in [
                (x > 0, i.saturating_sub(1)),
                (y > 0, i.saturating_sub(SIDE)),
                (x + 1 < SIDE, i + 1),
                (y + 1 < SIDE, i + SIDE),
            ] {
                if inside && std::mem::take(&mut grid[neighbor]) {
                    stack.push(neighbor);
                }
            }
        }
        let (w, h) = (right + 1 - left, bottom + 1 - top);
        // Discount lines of text, scattered specks and thin L-shaped shadows.
        if count >= minimum && w.min(h) >= 9 && w.max(h) >= 21 && count * 5 >= 2 * w * h {
            return true;
        }
    }
    false
}
