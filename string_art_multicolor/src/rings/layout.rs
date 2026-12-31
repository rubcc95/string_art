//! Which ring every pixel belongs to.

use std::f32::consts::PI;
use std::sync::Arc;

use string_art_core::geometry::{Point, Rect};

/// Ring of the pixels outside of the board.
pub const OUTSIDE: u8 = u8::MAX;

/// Most cells of the grid the membrane is solved on.
///
/// The cost of the solver grows with the cube of the side, and with `f32` it
/// never settles much beyond a thousand cells per side. The depth is smooth and
/// only its order matters, so a small grid gives almost the same rings.
const GRID_CELLS: usize = 384 * 384;
/// Most sweeps of the membrane solver per cell of the longest side, as a
/// safeguard: it takes between one and two.
const SWEEPS_PER_SIDE: usize = 8;
/// The solver stops when no pixel moves more than this fraction of the
/// highest one in a sweep. Only the order of the depths matters.
const TOLERANCE: f32 = 1e-5;

/// Splits the pixels whose center `inside` accepts in `count` rings of
/// (almost) the same number of pixels, by depth. The depth is computed on a grid
/// of at most [`GRID_CELLS`]; the split is made on the pixels themselves.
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
    layout_on(rect, count, inside, GRID_CELLS)
}

/// [`layout`] with the depth computed on a grid of at most `cells`.
fn layout_on(
    rect: Rect<usize>,
    count: u8,
    inside: impl Fn(Point<f32>) -> bool,
    cells: usize,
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
    let depth = depths(rect, &members, inside, cells);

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

/// Depth of every one of `members` (row-major indices of `rect`).
fn depths(
    rect: Rect<usize>,
    members: &[usize],
    inside: impl Fn(Point<f32>) -> bool,
    cells: usize,
) -> Vec<f32> {
    let (width, height) = (rect.width, rect.height);
    let area = width * height;
    if area <= cells {
        let mut mask = vec![false; area];
        for &i in members {
            mask[i] = true;
        }
        let membrane = Membrane::solve(width, height, &mask);
        return members
            .iter()
            .map(|&i| membrane.at(i % width, i / width))
            .collect();
    }

    let scale = (cells as f64 / area as f64).sqrt();
    let side = |pixels: usize| ((pixels as f64 * scale) as usize).max(1);
    let (columns, rows) = (side(width), side(height));
    // Pixels per cell.
    let (sx, sy) = (width as f32 / columns as f32, height as f32 / rows as f32);
    let mask: Vec<bool> = (0..columns * rows)
        .map(|i| {
            let (x, y) = ((i % columns) as f32 + 0.5, (i / columns) as f32 + 0.5);
            inside(Point::new(x * sx, y * sy))
        })
        .collect();
    let membrane = Membrane::solve(columns, rows, &mask);
    members
        .iter()
        .map(|&i| {
            let (x, y) = ((i % width) as f32 + 0.5, (i / width) as f32 + 0.5);
            membrane.sample(x / sx, y / sy)
        })
        .collect()
}

/// Height of a membrane fixed at zero off the board and inflated with uniform
/// pressure, one per cell of a grid.
struct Membrane {
    /// Row-major, with a border of one zero cell on every side.
    heights: Vec<f32>,
    /// Cells per row, border included.
    stride: usize,
    #[cfg(test)]
    sweeps: usize,
}

impl Membrane {
    /// Every cell of `mask` (row-major) ends at the mean of its four neighbours
    /// plus a constant push: the discrete Poisson equation. Solved by successive
    /// over-relaxation in checkerboard order, so a half is updated whole with
    /// the other fixed.
    fn solve(width: usize, height: usize, mask: &[bool]) -> Self {
        let stride = width + 2;
        let mut u = vec![0f32; stride * (height + 2)];
        let mut colors: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
        for (i, _) in mask.iter().enumerate().filter(|&(_, &inside)| inside) {
            let (x, y) = (i % width, i / width);
            colors[(x + y) % 2].push((y + 1) * stride + x + 1);
        }

        // Optimal over-relaxation for a full `width` × `height` grid.
        let cos = |side: usize| (PI / side.max(2) as f32).cos();
        let radius = 0.5 * (cos(width) + cos(height));
        let omega = 2. / (1. + (1. - radius * radius).sqrt());
        let most = SWEEPS_PER_SIDE * width.max(height).max(16);
        let mut sweeps = 0;
        while sweeps < most {
            sweeps += 1;
            let mut max_change = 0f32;
            let mut max_height = 0f32;
            for color in &colors {
                for &i in color {
                    let around = u[i - 1] + u[i + 1] + u[i - stride] + u[i + stride];
                    let change = omega * ((around + 1.) * 0.25 - u[i]);
                    u[i] += change;
                    max_change = max_change.max(change.abs());
                    max_height = max_height.max(u[i]);
                }
            }
            if sweeps > 10 && max_change <= TOLERANCE * max_height {
                break;
            }
        }
        Self {
            heights: u,
            stride,
            #[cfg(test)]
            sweeps,
        }
    }

    /// Height of the cell `(x, y)`.
    fn at(&self, x: usize, y: usize) -> f32 {
        self.heights[(y + 1) * self.stride + x + 1]
    }

    /// Height at a point of the grid, in cells, between the centers of the four
    /// closest ones.
    fn sample(&self, x: f32, y: f32) -> f32 {
        // The border shifts the cells by one, and their centers by a half.
        let (x, y) = (x + 0.5, y + 0.5);
        let rows = self.heights.len() / self.stride;
        let column = (x as usize).min(self.stride - 2);
        let row = (y as usize).min(rows - 2);
        let (fx, fy) = (x - column as f32, y - row as f32);
        let i = row * self.stride + column;
        let mix = |i: usize| self.heights[i] * (1. - fx) + self.heights[i + 1] * fx;
        mix(i) * (1. - fy) + mix(i + self.stride) * fy
    }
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

    /// Boards in `[0, 1]²`: convex, concave, with a hole and with a thin part.
    const SHAPES: [(&str, fn(f32, f32) -> bool); 4] = [
        ("ellipse", |x, y| (x - 0.5).hypot(y - 0.5) <= 0.5),
        ("L", |x, y| x < 0.375 || y > 0.625),
        ("annulus", |x, y| {
            (0.225..=0.5).contains(&(x - 0.5).hypot(y - 0.5))
        }),
        ("bridge", |x, y| {
            !(0.42..=0.58).contains(&x) || (y - 0.5).abs() < 0.02
        }),
    ];

    /// The small grid only moves the edges between rings a little.
    #[test]
    fn the_grid_gives_almost_the_same_rings() {
        // Same proportions as a 1024² image on the real grid.
        let (area, cells) = (320 * 320, 120 * 120);
        for (name, shape) in SHAPES {
            for (w, h) in [(320, 320), (452, 226), (640, 160), (160, 640)] {
                let rect = Rect::new(h, w);
                assert!(w * h > cells && w * h <= area + area / 100);
                let inside = |p: Point<f32>| shape(p.x / w as f32, p.y / h as f32);
                let (full, _) = layout_on(rect, 6, inside, usize::MAX);
                let (fast, pixels) = layout_on(rect, 6, inside, cells);
                let (min, max) = (pixels.iter().min().unwrap(), pixels.iter().max().unwrap());
                assert!(max - min <= 1, "{name} {w}x{h}: {pixels:?}");

                let total = pixels.iter().sum::<u64>();
                let mut moved = 0;
                for (&a, &b) in full.iter().zip(fast.iter()) {
                    assert_eq!(a == OUTSIDE, b == OUTSIDE);
                    assert!(a.abs_diff(b) <= 1, "{name} {w}x{h}: ring {a} became {b}");
                    moved += u64::from(a != b);
                }
                let moved = moved as f64 / total as f64;
                assert!(moved < 0.05, "{name} {w}x{h}: {moved}");
            }
        }
    }

    #[test]
    fn the_solver_settles_on_the_real_grid() {
        for (name, shape) in SHAPES {
            for (w, h) in [(384, 384), (768, 192), (192, 768)] {
                let mask: Vec<bool> = (0..w * h)
                    .map(|i| {
                        let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                        shape(x / w as f32, y / h as f32)
                    })
                    .collect();
                let sweeps = Membrane::solve(w, h, &mask).sweeps;
                assert!(sweeps < 2 * w.max(h), "{name} {w}x{h}: {sweeps} sweeps");
            }
        }
    }
}
