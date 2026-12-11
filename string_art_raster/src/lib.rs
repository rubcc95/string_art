//! How a segment becomes pixels: [`Line`] (the integer Bresenham line, every
//! pixel fully covered) and [`Strip`] (a thread of any width, with fractional
//! coverage).
//!
//! A raster only does geometry: it yields the index and the [`Coverage`] of
//! every pixel, and knows nothing of who reads them. [`Line`] yields the
//! constant [`Coverage::FULL`].
#![forbid(unsafe_code)]

use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Coverage, Frac};

/// Turns a segment into the pixels it covers, in two halves:
///
/// * where: [`Raster::hits`] yields a record of every pixel a thread as wide
///   as the raster supports can cover. It is geometry, not coverage, so it can
///   be kept and read back later with any width.
/// * how much: [`Raster::shape`] works out, once per segment and width, what
///   [`Raster::resolve`] needs to turn a hit into a pixel and its coverage.
///
/// [`Raster::for_each`] and [`Raster::for_each_hit`] put both halves together,
/// straight from the segment or from hits kept earlier. Both skip the pixels
/// with no coverage.
pub trait Raster: Copy {
    /// What is kept of every pixel.
    type Hit: Copy;

    /// What turns a hit into a coverage, for one segment and width.
    type Shape: Copy;

    /// Upper bound of the hits of `segment`, to reserve memory.
    fn max_hits(&self, segment: &Segment<f32>) -> u32;

    /// Visits the record of every pixel of `segment` that a thread as wide as
    /// this raster supports can cover. Pixels out of `rect` are dropped.
    fn hits(&self, rect: &Rect<usize>, segment: &Segment<f32>, visit: impl FnMut(Self::Hit));

    /// What [`Raster::resolve`] needs for `segment` drawn with a thread
    /// `width` pixels wide.
    fn shape(&self, segment: &Segment<f32>, width: f32) -> Self::Shape;

    /// The flat index and the coverage of `hit`, or `None` if the thread does
    /// not cover it.
    fn resolve(shape: &Self::Shape, hit: Self::Hit) -> Option<(usize, Coverage)>;

    /// Visits the flat index and the coverage of every pixel of `segment`
    /// covered by a thread `width` pixels wide.
    #[inline(always)]
    fn for_each(
        &self,
        rect: &Rect<usize>,
        segment: &Segment<f32>,
        width: f32,
        mut visit: impl FnMut(usize, Coverage),
    ) {
        let shape = self.shape(segment, width);
        self.hits(rect, segment, |hit| {
            if let Some((pixel, coverage)) = Self::resolve(&shape, hit) {
                visit(pixel, coverage);
            }
        });
    }

    /// Like [`Raster::for_each`], reading the `hits` that [`Raster::hits`]
    /// recorded for `segment`.
    #[inline(always)]
    fn for_each_hit(
        &self,
        segment: &Segment<f32>,
        width: f32,
        hits: &[Self::Hit],
        mut visit: impl FnMut(usize, Coverage),
    ) {
        let shape = self.shape(segment, width);
        for &hit in hits {
            if let Some((pixel, coverage)) = Self::resolve(&shape, hit) {
                visit(pixel, coverage);
            }
        }
    }
}

/// The integer Bresenham line: the start is included, the end is excluded and
/// every pixel is fully covered. The width of the thread does not matter.
#[derive(Clone, Copy, Debug, Default)]
pub struct Line;

impl Raster for Line {
    type Hit = u32;
    type Shape = ();

    /// Number of pixels the Bresenham line would yield, before dropping the
    /// ones outside the image.
    #[inline]
    fn max_hits(&self, segment: &Segment<f32>) -> u32 {
        let x0 = segment.start.x.floor() as i64;
        let y0 = segment.start.y.floor() as i64;
        let x1 = segment.end.x.floor() as i64;
        let y1 = segment.end.y.floor() as i64;

        (x1 - x0).abs().max((y1 - y0).abs()) as u32
    }

    #[inline(always)]
    fn hits(&self, rect: &Rect<usize>, segment: &Segment<f32>, mut visit: impl FnMut(u32)) {
        rect.for_each_pixel_index_in_segment(segment, |index| visit(index as u32));
    }

    #[inline(always)]
    fn shape(&self, _: &Segment<f32>, _: f32) {}

    #[inline(always)]
    fn resolve(_: &(), hit: u32) -> Option<(usize, Coverage)> {
        Some((hit as usize, Coverage::FULL))
    }

    /// Straight from the Bresenham walk, without the round trip through a hit.
    #[inline(always)]
    fn for_each(
        &self,
        rect: &Rect<usize>,
        segment: &Segment<f32>,
        _: f32,
        mut visit: impl FnMut(usize, Coverage),
    ) {
        rect.for_each_pixel_index_in_segment(segment, |index| visit(index, Coverage::FULL));
    }
}

/// Largest half-extent of a pixel seen from the normal of a line: half the
/// diagonal.
const HALF_DIAGONAL: f32 = 0.7072;

/// A thread of up to `max_width` pixels, anti-aliased.
///
/// The coverage of a pixel is how much of it the thread overlaps, measuring
/// along the normal of the segment: the overlap of the strip `[-w/2, w/2]`
/// with the footprint `[d - h, d + h]` of the pixel, divided by the footprint,
/// where `d` is the distance from the pixel center to the axis and `h` is half
/// the extent of the pixel along the normal (`0.5` for horizontal and vertical
/// segments, `0.707` for diagonal ones).
///
/// It preserves the mass: across any section, the coverage adds up to `w`. A
/// thread thinner than a pixel covers part of it, and a thicker one has a
/// plateau of full coverage with soft borders. With `w = 1` it behaves like
/// the line of Xiaolin Wu.
///
/// The axis runs between the exact end points of the segment. Along it, the
/// pixels whose center falls between those points are visited.
#[derive(Clone, Copy, Debug)]
pub struct Strip {
    max_width: f32,
}

impl Strip {
    /// A strip whose hits support threads up to `max_width` pixels wide.
    /// The cost (time and cache memory) grows with it.
    ///
    /// # Panics
    /// If `max_width` is not finite and positive.
    pub fn new(max_width: f32) -> Self {
        assert!(
            max_width.is_finite() && max_width > 0.0,
            "the width of the strip must be finite and positive"
        );
        Self { max_width }
    }

    /// The widest thread the strip supports.
    #[inline]
    pub fn max_width(&self) -> f32 {
        self.max_width
    }

    /// Farthest distance to the axis a stored pixel can have.
    #[inline]
    fn reach(&self) -> f32 {
        self.max_width * 0.5 + HALF_DIAGONAL
    }

    /// The per-candidate constants for a thread `width` pixels wide.
    #[inline]
    fn shape_of(&self, segment: &Segment<f32>, width: f32) -> Shape {
        let footprint = Frame::of(segment).map_or(0.5, |frame| frame.footprint);
        let width = if width.is_nan() {
            0.0
        } else {
            width.clamp(0.0, self.max_width)
        };
        let half = width * 0.5;
        let inv = f64::from(0.5 / footprint);
        let one = 4_294_967_296.0_f64;
        let scale = f64::from(self.reach() / 255.0);
        Shape {
            a: (f64::from(half + footprint) * inv * one).round() as i64,
            b: (scale * inv * one).round() as i64,
            max: (f64::from(half / footprint).min(1.0) * one).round() as i64,
        }
    }
}

/// A pixel of a [`Strip`]: its flat index and its distance to the axis,
/// quantized to a byte.
#[derive(Clone, Copy)]
#[repr(C, packed)]
pub struct StripHit {
    index: u32,
    dist: u8,
}

impl StripHit {
    #[inline]
    pub fn pixel(self) -> usize {
        self.index as usize
    }

    /// Distance to the axis, in units of `reach / 255`.
    #[inline]
    pub fn dist(self) -> u8 {
        self.dist
    }
}

impl std::fmt::Debug for StripHit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (index, dist) = (self.index, self.dist);
        f.debug_struct("StripHit")
            .field("index", &index)
            .field("dist", &dist)
            .finish()
    }
}

/// What a [`Strip`] needs to turn a distance into a coverage.
///
/// The coverage is a trapezoid of the distance: it falls linearly from a
/// plateau to zero. Seen from the quantized distance of a hit that is
/// `clamp(a - b * dist, 0, max)`, in integers, with the three constants worked
/// out once per candidate, in units of `2^-32` (one is `2^32`). The search
/// loop does no float math per pixel.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// Coverage at distance zero if there were no plateau.
    a: i64,
    /// Fall of the coverage per unit of [`StripHit::dist`].
    b: i64,
    /// The plateau: the largest coverage, at most one.
    max: i64,
}

impl Shape {
    /// The coverage of `hit`, or `None` if it has none.
    #[inline(always)]
    fn coverage(&self, hit: StripHit) -> Option<Coverage> {
        const ONE: i64 = 1 << 32;
        let covered = (self.a - self.b * i64::from(hit.dist())).clamp(0, self.max);
        (covered > 0).then(|| Coverage::from_uncovered(Frac::from_bits((ONE - covered) as u32)))
    }
}

/// Frame of a segment where `u` is its major axis.
struct Frame {
    /// Whether `u` is `x` (otherwise `u` is `y`).
    x_major: bool,
    u0: f32,
    v0: f32,
    u1: f32,
    /// `dv / du`, at most 1 in magnitude.
    slope: f32,
    /// Cosine of the angle between the segment and the major axis.
    cos: f32,
    /// Half the extent of a pixel along the normal.
    footprint: f32,
}

impl Frame {
    fn of(segment: &Segment<f32>) -> Option<Self> {
        let (x0, y0) = (segment.start.x, segment.start.y);
        let (dx, dy) = (segment.end.x - x0, segment.end.y - y0);
        let len = dx.hypot(dy);
        if !len.is_finite() || len <= 0.0 {
            return None;
        }
        let x_major = dx.abs() >= dy.abs();
        let (u0, v0, du, dv) = if x_major {
            (x0, y0, dx, dy)
        } else {
            (y0, x0, dy, dx)
        };
        Some(Self {
            x_major,
            u0,
            v0,
            u1: u0 + du,
            slope: dv / du,
            cos: du.abs() / len,
            footprint: 0.5 * (du.abs() + dv.abs()) / len,
        })
    }
}

impl Raster for Strip {
    type Hit = StripHit;
    type Shape = Shape;

    fn max_hits(&self, segment: &Segment<f32>) -> u32 {
        let Some(frame) = Frame::of(segment) else {
            return 0;
        };
        let reach_v = (self.max_width * 0.5 + frame.footprint) / frame.cos;
        let columns = (frame.u1 - frame.u0).abs().floor() as u32 + 2;
        let rows = (2.0 * reach_v).floor() as u32 + 2;
        columns.saturating_mul(rows)
    }

    fn hits(&self, rect: &Rect<usize>, segment: &Segment<f32>, mut visit: impl FnMut(StripHit)) {
        let Some(frame) = Frame::of(segment) else {
            return;
        };
        let width = rect.width as i64;
        let height = rect.height as i64;
        let to_byte = 255.0 / self.reach();
        let reach_v = (self.max_width * 0.5 + frame.footprint) / frame.cos;

        let (u_min, u_max) = if frame.u0 <= frame.u1 {
            (frame.u0, frame.u1)
        } else {
            (frame.u1, frame.u0)
        };
        // Columns (rows, if `y` is the major axis) whose center is on the
        // segment: `i + 0.5` in `[u_min, u_max]`.
        let first = (u_min - 0.5).ceil() as i64;
        let last = (u_max - 0.5).floor() as i64;

        for i in first..=last {
            let u = i as f32 + 0.5;
            let v = frame.v0 + (u - frame.u0) * frame.slope;
            let j_first = (v - reach_v - 0.5).ceil() as i64;
            let j_last = (v + reach_v - 0.5).floor() as i64;
            for j in j_first..=j_last {
                let (x, y) = if frame.x_major { (i, j) } else { (j, i) };
                if x < 0 || y < 0 || x >= width || y >= height {
                    continue;
                }
                let d = (j as f32 + 0.5 - v).abs() * frame.cos;
                let dist = (d * to_byte + 0.5).min(255.0) as u8;
                visit(StripHit {
                    index: (y * width + x) as u32,
                    dist,
                });
            }
        }
    }

    #[inline(always)]
    fn shape(&self, segment: &Segment<f32>, width: f32) -> Shape {
        self.shape_of(segment, width)
    }

    #[inline(always)]
    fn resolve(shape: &Shape, hit: StripHit) -> Option<(usize, Coverage)> {
        shape.coverage(hit).map(|coverage| (hit.pixel(), coverage))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use string_art_core::geometry::Point;

    fn segment(x0: f32, y0: f32, x1: f32, y1: f32) -> Segment<f32> {
        Segment {
            start: Point { x: x0, y: y0 },
            end: Point { x: x1, y: y1 },
        }
    }

    fn fraction(coverage: Coverage) -> f32 {
        coverage.mass().to_num()
    }

    fn mass(strip: &Strip, rect: &Rect<usize>, segment: &Segment<f32>, width: f32) -> f32 {
        let mut total = 0.0;
        strip.for_each(rect, segment, width, |_, cov| total += fraction(cov));
        total
    }

    #[test]
    fn line_matches_the_bresenham_walk() {
        let rect = Rect::new(64usize, 64usize);
        let s = segment(3.2, 60.7, 58.9, 4.1);
        let mut expected = Vec::new();
        rect.for_each_pixel_index_in_segment(&s, |i| expected.push(i));
        let mut got = Vec::new();
        Line.for_each(&rect, &s, 1.0, |i, cov| {
            assert_eq!(cov, Coverage::FULL);
            got.push(i)
        });
        assert_eq!(expected, got);
        let mut hits = Vec::new();
        Line.hits(&rect, &s, |h| hits.push(h));
        let mut from_hits = Vec::new();
        Line.for_each_hit(&s, 1.0, &hits, |i, cov| {
            assert_eq!(cov, Coverage::FULL);
            from_hits.push(i)
        });
        assert_eq!(expected, from_hits);
        assert!(Line.max_hits(&s) as usize >= expected.len());
    }

    #[test]
    fn strip_preserves_the_mass_of_the_thread() {
        let rect = Rect::new(128usize, 128usize);
        let strip = Strip::new(6.0);
        for s in [
            segment(10.3, 5.7, 90.1, 33.9),
            segment(100.0, 20.0, 20.0, 110.5),
            segment(15.5, 15.5, 100.5, 15.5),
            segment(30.2, 12.0, 41.7, 117.0),
            segment(12.0, 100.0, 110.0, 20.0),
        ] {
            let len = (s.end.x - s.start.x).hypot(s.end.y - s.start.y);
            for width in [0.1, 0.25, 0.5, 1.0, 2.0, 3.5, 6.0] {
                let got = mass(&strip, &rect, &s, width);
                let want = width * len;
                assert!(
                    (got - want).abs() <= 0.06 * want + 0.5,
                    "width {width}: mass {got}, expected {want}"
                );
            }
        }
    }

    #[test]
    fn strip_of_width_one_on_a_pixel_row_covers_that_row() {
        let rect = Rect::new(32usize, 32usize);
        let strip = Strip::new(1.0);
        // The axis runs through the centers of row 10.
        let s = segment(2.0, 10.5, 20.0, 10.5);
        strip.for_each(&rect, &s, 1.0, |index, cov| {
            let cov = fraction(cov);
            if index / 32 == 10 {
                assert!((cov - 1.0).abs() < 0.02, "cov {cov}");
            } else {
                assert!(cov < 0.02, "cov {cov} outside the row");
            }
        });
    }

    #[test]
    fn a_thin_thread_covers_less_than_a_pixel() {
        let rect = Rect::new(32usize, 32usize);
        let strip = Strip::new(1.0);
        let s = segment(2.0, 10.5, 20.0, 10.5);
        let mut peak: f32 = 0.0;
        strip.for_each(&rect, &s, 0.25, |_, cov| peak = peak.max(fraction(cov)));
        assert!((peak - 0.25).abs() < 0.02, "peak {peak}");
    }

    #[test]
    fn strip_skips_the_pixels_it_does_not_cover() {
        let rect = Rect::new(64usize, 64usize);
        let strip = Strip::new(4.0);
        let s = segment(3.3, 7.1, 60.2, 51.8);
        let mut hits = Vec::new();
        strip.hits(&rect, &s, |hit| hits.push(hit));
        for width in [0.0, 0.3, 1.0, 4.0] {
            strip.for_each(&rect, &s, width, |_, cov| assert!(fraction(cov) > 0.0));
            strip.for_each_hit(&s, width, &hits, |_, cov| assert!(fraction(cov) > 0.0));
        }
    }

    #[test]
    fn strip_drops_pixels_outside_the_rect() {
        let rect = Rect::new(16usize, 16usize);
        let strip = Strip::new(3.0);
        let s = segment(-10.0, 8.0, 30.0, 8.0);
        strip.hits(&rect, &s, |hit| assert!(hit.pixel() < 16 * 16));
    }

    #[test]
    fn max_hits_bounds_the_hits() {
        let rect = Rect::new(128usize, 128usize);
        let strip = Strip::new(5.0);
        for s in [
            segment(10.3, 5.7, 90.1, 33.9),
            segment(30.2, 12.0, 41.7, 117.0),
            segment(12.0, 100.0, 110.0, 20.0),
            segment(15.5, 15.5, 100.5, 15.5),
        ] {
            let mut count = 0u32;
            strip.hits(&rect, &s, |_| count += 1);
            assert!(
                count <= strip.max_hits(&s),
                "{count} > {}",
                strip.max_hits(&s)
            );
        }
    }
}
