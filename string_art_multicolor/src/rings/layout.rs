//! Which ring every pixel belongs to.

use std::f32::consts::PI;
use std::sync::Arc;

use string_art_core::geometry::{Point, Rect};

/// Ring of the pixels outside of the board.
pub const OUTSIDE: u8 = u8::MAX;

/// Most sweeps of the membrane solver, as a safeguard.
const MAX_SWEEPS: usize = 100_000;
/// The solver stops when no pixel moves more than this fraction of the
/// highest one in a sweep. Only the order of the depths matters.
const TOLERANCE: f32 = 1e-5;

/// Splits the pixels whose center `inside` accepts in `count` rings of
/// (almost) the same number of pixels, by depth.
///
/// Returns `(ring_of, ring_pixels)`: `ring_of` has one ring index per pixel
/// (`0..count` or [`OUTSIDE`]), row-major; `ring_pixels` has the pixel count of
/// each ring.
///
/// When `count == 1`, skips the membrane solver and only masks the board.
///
/// # Panics
/// If `count` is not in `1..=254`.
pub(crate) fn layout(
    rect: Rect<usize>,
    count: u8,
    inside: impl Fn(Point<f32>) -> bool,
) -> (Arc<[u8]>, Vec<u64>) {
    assert!((1..OUTSIDE).contains(&count), "rings in 1..=254");
    let (width, height) = (rect.width, rect.height);
    let mut ring_of = vec![OUTSIDE; width * height];

    if count == 1 {
        let mut inside_count = 0u64;
        for y in 0..height {
            for x in 0..width {
                if inside(Point::new(x as f32 + 0.5, y as f32 + 0.5)) {
                    ring_of[y * width + x] = 0;
                    inside_count += 1;
                }
            }
        }
        return (Arc::from(ring_of), vec![inside_count]);
    }

    let mut members = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if inside(Point::new(x as f32 + 0.5, y as f32 + 0.5)) {
                members.push(y * width + x);
            }
        }
    }
    let depth = membrane(rect, &members);

    let mut order: Vec<usize> = (0..members.len()).collect();
    order.sort_by(|&a, &b| depth[a].total_cmp(&depth[b]).then(a.cmp(&b)));
    let mut pixels = vec![0u64; usize::from(count)];
    let total = members.len();
    for (rank, &member) in order.iter().enumerate() {
        let ring = rank * usize::from(count) / total;
        ring_of[members[member]] = ring as u8;
        pixels[ring] += 1;
    }
    (Arc::from(ring_of), pixels)
}

/// Height of a membrane fixed at zero outside of `members` (row-major indices
/// of `rect`) and inflated with uniform pressure, one per member.
///
/// Every member ends at the mean of its four neighbours plus a constant push:
/// the discrete Poisson equation. Solved by successive over-relaxation in
/// checkerboard order, so a half is updated whole with the other fixed.
fn membrane(rect: Rect<usize>, members: &[usize]) -> Vec<f32> {
    let (width, height) = (rect.width, rect.height);
    // Non-members are never updated, so they stay at the fixed zero. The
    // extra slot at the end stands for every neighbour off the image.
    let off = width * height;
    let mut u = vec![0f32; off + 1];
    let at = |x: isize, y: isize| -> usize {
        if x < 0 || y < 0 || x >= width as isize || y >= height as isize {
            off
        } else {
            y as usize * width + x as usize
        }
    };
    let mut colors: [Vec<(usize, [usize; 4])>; 2] = [Vec::new(), Vec::new()];
    for &index in members {
        let (x, y) = ((index % width) as isize, (index / width) as isize);
        let neighbours = [at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1)];
        colors[(index % width + index / width) % 2].push((index, neighbours));
    }

    // Optimal over-relaxation for a square grid of side `side`.
    let side = width.max(height).max(2) as f32;
    let omega = 2. / (1. + (PI / side).sin());
    for sweep in 0..MAX_SWEEPS {
        let mut max_change = 0f32;
        let mut max_height = 0f32;
        for color in &colors {
            for &(i, [l, r, t, b]) in color {
                let target = (u[l] + u[r] + u[t] + u[b] + 1.) * 0.25;
                let change = omega * (target - u[i]);
                u[i] += change;
                max_change = max_change.max(change.abs());
                max_height = max_height.max(u[i]);
            }
        }
        if sweep > 10 && max_change <= TOLERANCE * max_height {
            break;
        }
    }
    members.iter().map(|&i| u[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ellipse(p: Point<f32>, w: f32, h: f32) -> bool {
        let (dx, dy) = (p.x / w * 2. - 1., p.y / h * 2. - 1.);
        dx * dx + dy * dy <= 1.
    }

    #[test]
    fn rings_have_the_same_pixels() {
        let rect = Rect::new(60, 90);
        let (ring_of, pixels) = layout(rect, 5, |p| ellipse(p, 90., 60.));
        let (min, max) = (pixels.iter().min().unwrap(), pixels.iter().max().unwrap());
        assert!(max - min <= 1, "{pixels:?}");
        let inside = ring_of.iter().filter(|&&r| r != OUTSIDE).count();
        assert_eq!(inside as u64, pixels.iter().sum::<u64>());
    }

    #[test]
    fn rings_grow_towards_the_center() {
        let (w, h) = (90, 60);
        let (ring_of, _) = layout(Rect::new(h, w), 4, |p| ellipse(p, w as f32, h as f32));
        let ring = |x: usize, y: usize| ring_of[y * w + x];
        assert_eq!(ring(0, 0), OUTSIDE, "corner is off the board");
        assert_eq!(ring(w / 2, h / 2), 3, "center is innermost");
        assert_eq!(ring(1, h / 2), 0, "border is outermost");
        // Along a radius the ring never decreases.
        let row: Vec<u8> = (1..w / 2).map(|x| ring(x, h / 2)).collect();
        assert!(row.windows(2).all(|p| p[0] <= p[1]), "{row:?}");
    }

    /// In an L, the inner rings keep away from every border, also from the
    /// reentrant corner.
    #[test]
    fn concave_shapes_keep_the_inner_rings_inside() {
        let side = 80;
        let inside = |p: Point<f32>| p.x < 30. || p.y > 50.;
        let (ring_of, _) = layout(Rect::new(side, side), 4, inside);
        for y in 0..side {
            for x in 0..side {
                let ring = ring_of[y * side + x];
                if ring == OUTSIDE || ring < 2 {
                    continue;
                }
                let neighbours = [(1, 0), (-1, 0), (0, 1), (0, -1)];
                for (dx, dy) in neighbours {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    assert!(nx >= 0 && ny >= 0 && nx < side as isize && ny < side as isize);
                    let n = ring_of[ny as usize * side + nx as usize];
                    assert_ne!(n, OUTSIDE, "ring {ring} touches the border at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn one_ring_is_the_board() {
        let (ring_of, pixels) = layout(Rect::new(10, 10), 1, |p| p.x < 5.);
        assert_eq!(pixels, [50]);
        assert!(ring_of.iter().all(|&r| r == 0 || r == OUTSIDE));
    }
}
