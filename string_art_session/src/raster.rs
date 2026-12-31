//! Software rasterizer for the live preview of a computation.
//!
//! The lines arrive in the order the computation picks them, and every new
//! line goes *under* the ones already drawn. The canvas therefore composites
//! front to back (Porter-Duff "destination over"): each pixel keeps the
//! premultiplied colour and the coverage of everything in front of it, and a
//! new line only fills what is still uncovered. Drawing a line is O(its
//! pixels), whatever the number of lines already drawn.
//!
//! The accumulation is kept in `f32`: thousands of faint threads add up in
//! steps far below 1/255, which a `u8` buffer would lose.

use string_art::geometry::Segment;

use crate::memory::{self, Lease};

/// Total pixels of the raster, whatever the resolution of the computation.
/// The raster keeps the aspect of the computation; only the amount of pixels
/// is fixed.
pub const RASTER_PIXELS: usize = 1024 * 1024;

/// Coverage from which a pixel is considered opaque: nothing drawn after it
/// would be visible.
const OPAQUE: f32 = 1. - 1. / 512.;

/// Colour in `0.0..=1.0` per channel.
pub type Rgb = [f32; 3];

/// A raster of the lines drawn so far.
pub struct Canvas {
    width: usize,
    height: usize,
    /// Factor from computation pixels to raster pixels.
    scale: f32,
    /// Premultiplied RGBA of everything drawn, in row-major order.
    pixels: Vec<[f32; 4]>,
    _lease: Lease<'static>,
}

impl Canvas {
    /// Factor from computation pixels to raster pixels that brings a
    /// computation of `width` × `height` pixels to [`RASTER_PIXELS`].
    fn scale(width: usize, height: usize) -> f32 {
        let pixels = (width.max(1) as f64) * (height.max(1) as f64);
        (RASTER_PIXELS as f64 / pixels).sqrt() as f32
    }

    /// Raster size for a computation of `width` × `height` pixels.
    fn size(width: usize, height: usize, scale: f32) -> (usize, usize) {
        let side = |value: usize| ((value as f32 * scale).round() as usize).max(1);
        (side(width), side(height))
    }

    /// Bytes the canvas holds for a computation of `width` × `height`
    /// pixels: the accumulation buffer and one published image.
    pub fn bytes(width: usize, height: usize) -> usize {
        Self::bytes_with_scale(width, height, Self::scale(width, height))
    }

    fn bytes_with_scale(width: usize, height: usize, scale: f32) -> usize {
        let (width, height) = Self::size(width, height, scale);
        width
            .saturating_mul(height)
            .saturating_mul(size_of::<[f32; 4]>() + 4)
    }

    /// An empty canvas of about [`RASTER_PIXELS`] for a computation of
    /// `width` × `height` pixels, or `None` if it does not fit in the memory
    /// budget.
    pub fn try_new(width: usize, height: usize) -> Option<Self> {
        Self::with_scale(width, height, Self::scale(width, height))
    }

    /// An empty canvas of `scale` raster pixels per computation pixel.
    fn with_scale(width: usize, height: usize, scale: f32) -> Option<Self> {
        let lease = memory::try_lease(Self::bytes_with_scale(width, height, scale))?;
        let (width, height) = Self::size(width, height, scale);
        let len = width * height;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len).ok()?;
        pixels.resize(len, [0.; 4]);
        Some(Self {
            width,
            height,
            scale,
            pixels,
            _lease: lease,
        })
    }

    /// Draws `segment` (in computation pixels) under everything drawn so far,
    /// `thickness` computation pixels wide, with area antialiasing. It hides
    /// `opacity`, in `[0, 1]`, of what is under it.
    ///
    /// The line is walked along its major axis. Every column (or row, for
    /// steep lines) is crossed by a span of `thickness` measured
    /// perpendicularly, and each pixel gets the length of the span it holds.
    /// Below one pixel of thickness this spreads the line over two pixels with
    /// a total coverage equal to its thickness, which is what a thin thread
    /// looks like from far away.
    pub fn draw_under(
        &mut self,
        segment: &Segment<f32>,
        color: Rgb,
        thickness: f32,
        opacity: f32,
    ) {
        let scale = self.scale;
        let (x0, y0) = (segment.start.x * scale, segment.start.y * scale);
        let (x1, y1) = (segment.end.x * scale, segment.end.y * scale);
        let thickness = thickness * scale;
        if ![x0, y0, x1, y1, thickness].iter().all(|v| v.is_finite()) || thickness <= 0. {
            return;
        }

        // `u` is the major axis and `v` the minor one.
        let steep = (y1 - y0).abs() > (x1 - x0).abs();
        let (mut u0, mut v0, mut u1, mut v1) = if steep {
            (y0, x0, y1, x1)
        } else {
            (x0, y0, x1, y1)
        };
        if u0 > u1 {
            std::mem::swap(&mut u0, &mut u1);
            std::mem::swap(&mut v0, &mut v1);
        }
        let length = u1 - u0;
        if length <= f32::EPSILON {
            return;
        }
        let slope = (v1 - v0) / length;
        let half = 0.5 * thickness * (1. + slope * slope).sqrt();

        let (u_len, v_len) = if steep {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        let first_u = (u0.floor().max(0.)) as usize;
        let end_u = (u1.ceil().max(0.) as usize).min(u_len);

        for u in first_u..end_u {
            let u_lo = u as f32;
            // Part of this column the segment spans (only partial at the ends).
            let along = (u1.min(u_lo + 1.) - u0.max(u_lo)).clamp(0., 1.);
            if along <= 0. {
                continue;
            }
            let center = v0 + (u_lo + 0.5 - u0) * slope;
            let (lo, hi) = (center - half, center + half);
            let first_v = lo.floor().max(0.) as usize;
            let end_v = (hi.ceil().max(0.) as usize).min(v_len);

            for v in first_v..end_v {
                let v_lo = v as f32;
                let across = (hi.min(v_lo + 1.) - lo.max(v_lo)).clamp(0., 1.);
                let coverage = along * across;
                if coverage <= 0. {
                    continue;
                }
                let index = if steep {
                    u * self.width + v
                } else {
                    v * self.width + u
                };
                blend_under(&mut self.pixels[index], color, coverage * opacity);
            }
        }
    }

    /// Width and height of the raster.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    /// The canvas over `background`, as RGBA bytes. Pixels outside the ellipse
    /// inscribed in the canvas (the board) are transparent. `None` without
    /// memory for them.
    pub fn to_rgba(&self, background: Rgb) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(self.pixels.len() * 4).ok()?;

        let to_u8 = |value: f32| (value * 255. + 0.5).clamp(0., 255.) as u8;
        let outside = [0; 4];

        let (rx, ry) = (self.width as f32 / 2., self.height as f32 / 2.);
        for (y, row) in self.pixels.chunks_exact(self.width).enumerate() {
            // Columns whose centre lies inside the ellipse.
            let dy = (y as f32 + 0.5 - ry) / ry;
            let (start, end) = if dy.abs() < 1. {
                let half = rx * (1. - dy * dy).sqrt();
                let start = (rx - half - 0.5).ceil().clamp(0., self.width as f32) as usize;
                let end = (rx + half - 0.5).floor() as isize + 1;
                (start, (end.max(0) as usize).clamp(start, self.width))
            } else {
                (0, 0)
            };

            for _ in 0..start {
                bytes.extend_from_slice(&outside);
            }
            for &[r, g, b, a] in &row[start..end] {
                let rest = 1. - a;
                bytes.extend_from_slice(&[
                    to_u8(r + background[0] * rest),
                    to_u8(g + background[1] * rest),
                    to_u8(b + background[2] * rest),
                    255,
                ]);
            }
            for _ in end..self.width {
                bytes.extend_from_slice(&outside);
            }
        }

        Some(bytes)
    }
}

/// Puts `color` with `alpha` behind `pixel` (premultiplied).
#[inline]
fn blend_under(pixel: &mut [f32; 4], color: Rgb, alpha: f32) {
    let visible = 1. - pixel[3];
    if visible <= 1. - OPAQUE {
        return;
    }
    let weight = alpha * visible;
    pixel[0] += color[0] * weight;
    pixel[1] += color[1] * weight;
    pixel[2] += color[2] * weight;
    pixel[3] += weight;
}

#[cfg(test)]
mod tests {
    use super::*;
    use string_art::geometry::Point;

    fn segment(x0: f32, y0: f32, x1: f32, y1: f32) -> Segment<f32> {
        Segment {
            start: Point { x: x0, y: y0 },
            end: Point { x: x1, y: y1 },
        }
    }

    fn canvas(width: usize, height: usize) -> Canvas {
        Canvas::with_scale(width, height, 1.).unwrap()
    }

    #[test]
    fn the_raster_has_a_fixed_amount_of_pixels() {
        for side in [256, 1024, 2048] {
            let canvas = Canvas::try_new(side, side).unwrap();
            assert_eq!((canvas.width, canvas.height), (1024, 1024), "side {side}");
        }
    }

    #[test]
    fn the_raster_keeps_the_aspect_of_the_computation() {
        let canvas = Canvas::try_new(2000, 1000).unwrap();
        assert_eq!((canvas.width, canvas.height), (1448, 724));
        let pixels = (canvas.width * canvas.height) as f32;
        assert!((pixels / RASTER_PIXELS as f32 - 1.).abs() < 0.01);
    }

    #[test]
    fn a_line_is_scaled_with_the_raster() {
        let mut canvas = Canvas::try_new(256, 256).unwrap();
        canvas.draw_under(&segment(0., 100.3, 256., 100.3), [0.; 3], 0.5, 1.);
        for x in [0, 500, 1023] {
            let column: f32 = (0..1024).map(|y| alpha(&canvas, x, y)).sum();
            assert!((column - 2.).abs() < 1e-3, "column {x}: {column}");
        }
    }

    fn alpha(canvas: &Canvas, x: usize, y: usize) -> f32 {
        canvas.pixels[y * canvas.width + x][3]
    }

    #[test]
    fn a_horizontal_line_covers_its_thickness_per_column() {
        for thickness in [0.3, 1., 2.5] {
            let mut canvas = canvas(16, 16);
            canvas.draw_under(&segment(0., 7.3, 16., 7.3), [0.; 3], thickness, 1.);
            for x in 0..16 {
                let column: f32 = (0..16).map(|y| alpha(&canvas, x, y)).sum();
                assert!(
                    (column - thickness).abs() < 1e-4,
                    "thickness {thickness}, column {x}: {column}"
                );
            }
        }
    }

    #[test]
    fn a_steep_line_is_drawn_along_its_rows() {
        let mut canvas = canvas(16, 16);
        canvas.draw_under(&segment(4.5, 0., 5.5, 16.), [0.; 3], 1., 1.);
        for y in 0..16 {
            let row: f32 = (0..16).map(|x| alpha(&canvas, x, y)).sum();
            assert!(row > 0.9 && row < 1.1, "row {y}: {row}");
        }
    }

    #[test]
    fn new_lines_go_under_the_old_ones() {
        let mut canvas = canvas(4, 4);
        let red = [1., 0., 0.];
        let blue = [0., 0., 1.];
        canvas.draw_under(&segment(0., 1.5, 4., 1.5), red, 1., 1.);
        canvas.draw_under(&segment(0., 1.5, 4., 1.5), blue, 1., 1.);
        let [r, _, b, a] = canvas.pixels[canvas.width + 2];
        assert!((r - 1.).abs() < 1e-6 && b.abs() < 1e-6 && (a - 1.).abs() < 1e-6);
    }

    #[test]
    fn half_covered_pixels_let_the_next_line_through() {
        let mut canvas = canvas(4, 4);
        canvas.draw_under(&segment(0., 1.5, 4., 1.5), [1., 0., 0.], 0.5, 1.);
        canvas.draw_under(&segment(0., 1.5, 4., 1.5), [0., 0., 1.], 1., 1.);
        let [r, _, b, a] = canvas.pixels[canvas.width + 2];
        assert!((r - 0.5).abs() < 1e-6 && (b - 0.5).abs() < 1e-6 && (a - 1.).abs() < 1e-6);
    }

    #[test]
    fn translucent_lines_let_the_next_one_through() {
        let mut canvas = canvas(4, 4);
        for color in [[1., 0., 0.], [0., 0., 1.]] {
            canvas.draw_under(&segment(0., 1.5, 4., 1.5), color, 1., 0.5);
        }
        let [r, _, b, a] = canvas.pixels[canvas.width + 2];
        assert!((r - 0.5).abs() < 1e-6 && (b - 0.25).abs() < 1e-6 && (a - 0.75).abs() < 1e-6);
    }

    #[test]
    fn lines_outside_the_canvas_are_clipped() {
        let mut canvas = canvas(8, 8);
        canvas.draw_under(&segment(-10., -10., 20., 20.), [0.; 3], 3., 1.);
        canvas.draw_under(&segment(-5., 100., 50., 100.), [0.; 3], 3., 1.);
        canvas.draw_under(&segment(f32::NAN, 0., 1., 1.), [0.; 3], 1., 1.);
        assert!(alpha(&canvas, 4, 4) > 0.);
    }

    #[test]
    fn the_image_composites_over_the_background_inside_the_board() {
        let mut canvas = canvas(8, 8);
        canvas.draw_under(&segment(0., 4.5, 8., 4.5), [0.; 3], 1., 1.);
        let bytes = canvas.to_rgba([1., 0.5, 0.]).unwrap();
        let pixel = |x: usize, y: usize| &bytes[(y * 8 + x) * 4..][..4];
        // Corner: outside the board.
        assert_eq!(pixel(0, 0), &[0; 4]);
        // Centre, untouched row: the board.
        assert_eq!(pixel(4, 2), &[255, 128, 0, 255]);
        // On the line: black thread.
        assert_eq!(pixel(4, 4), &[0, 0, 0, 255]);
    }
}
