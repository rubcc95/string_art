//! An elliptic board: nails evenly spaced on the ellipse inscribed in a
//! rectangle, and a segment between every two of them far enough apart.

use std::f32::consts::PI;
use std::fmt::{Display, Formatter};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use string_art_core::board::{Board, Candidate, SegmentId};
use string_art_core::geometry::{self, Rect, Segment};
use string_art_nails::{Anchor, Link, NailShape};

/// How often the cancellation flag is checked while the segments are built.
const CANCEL_CHECK_INTERVAL: usize = 1024;

#[derive(Debug, Clone)]
pub struct Ellipse<N: NailShape> {
    segments: Vec<Segment<f32>>,
    /// Rectangle the ellipse is inscribed in.
    rect: Rect<f32>,
    shape: N,
    min_nail_distance: usize,
    nail_count: usize,
    /// Nails a candidate can reach from any nail.
    reach: usize,
    // Not read after construction, but kept as part of the board
    // state. If a consumer needs it, an accessor will be added.
    #[allow(dead_code)]
    nails: Vec<N::Nail>,
}

impl<N: NailShape> Ellipse<N> {
    /// Links per nail.
    const LINKS: usize = N::LINKS as usize;
    /// Segments per pair of nails.
    const SQ_LINKS: usize = Self::LINKS * Self::LINKS;

    pub fn new(
        rect: Rect<f32>,
        shape: N,
        nail_count: usize,
        min_nail_distance: usize,
    ) -> Result<Self, Error<N::Error>> {
        static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);
        Self::new_with_cancel(rect, shape, nail_count, min_nail_distance, &NEVER_CANCEL)
    }

    /// Builds the ellipse, periodically checking `cancel`. When the flag is
    /// raised, the partially built board is dropped and [`Error::Cancelled`] is
    /// returned.
    pub fn new_with_cancel(
        rect: Rect<f32>,
        shape: N,
        nail_count: usize,
        min_nail_distance: usize,
        cancel: &AtomicBool,
    ) -> Result<Self, Error<N::Error>> {
        // The bound is not optional: `reach` is `nail_count - 2 * min - 1`
        // and `index_of` solves for `nail_count - (min + 1)`. With `min` too
        // large that overflows (in release, wrapping the segment index).
        let max_distance = nail_count.saturating_sub(1) / 2;
        if min_nail_distance > max_distance {
            return Err(Error::Distancer(max_distance));
        }

        // Every reservation is fallible: on wasm a failed allocation aborts
        // the thread instead of panicking, so running out of memory has to be
        // reported as an error before it happens.
        let mut nails = Vec::new();
        try_reserve(&mut nails, nail_count)?;
        nails.extend((0..nail_count).map(|i| {
            let theta = 2.0 * PI * i as f32 / nail_count as f32;
            shape.nail(
                geometry::Point {
                    x: 0.5 * rect.width * (1.0 + theta.cos()),
                    y: 0.5 * rect.height * (1.0 + theta.sin()),
                },
                theta,
            )
        }));

        // Exact number of segments the iterator below will produce. Reserving
        // once avoids repeated reallocations of a potentially huge vector.
        let capacity = Self::segment_count(nail_count, min_nail_distance);
        let mut segments = Vec::new();
        try_reserve(&mut segments, capacity)?;
        for (created, (big, small)) in Self::get_anchors(nail_count, min_nail_distance).enumerate()
        {
            if created % CANCEL_CHECK_INTERVAL == 0 && cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let segment = shape
                .segment(
                    (&nails[small.nail], small.link),
                    (&nails[big.nail], big.link),
                )
                .map_err(Error::Nail)?;
            segments.push(segment);
        }

        Ok(Self {
            segments,
            rect,
            shape,
            min_nail_distance,
            nail_count,
            reach: nail_count - 2 * min_nail_distance - 1,
            nails,
        })
    }

    /// Whether `point` is inside the ellipse inscribed in the rectangle.
    pub fn is_inside(&self, point: geometry::Point<f32>) -> bool {
        let (rx, ry) = (0.5 * self.rect.width, 0.5 * self.rect.height);
        if rx <= 0. || ry <= 0. {
            return false;
        }
        let (dx, dy) = ((point.x - rx) / rx, (point.y - ry) / ry);
        dx * dx + dy * dy <= 1.
    }

    /// The nail shape.
    pub fn shape(&self) -> &N {
        &self.shape
    }

    pub fn nail_count(&self) -> usize {
        self.nail_count
    }

    /// Number of segments of a board of `nail_count` nails separated by at
    /// least `min_nail_distance` (which must be valid, see [`Self::new`]).
    pub fn segment_count(nail_count: usize, min_nail_distance: usize) -> usize {
        Self::pair_count(nail_count, min_nail_distance).saturating_mul(Self::SQ_LINKS)
    }

    /// Bytes the board allocates for `nail_count` nails separated by at least
    /// `min_nail_distance`: the segment list plus the nails.
    ///
    /// It is pure arithmetic, so callers can reject a configuration before
    /// building anything. Returns `None` when the parameters are invalid (the
    /// same bound [`Self::new`] rejects) or the size does not fit in `usize`.
    pub fn estimated_bytes(nail_count: usize, min_nail_distance: usize) -> Option<usize> {
        if min_nail_distance > nail_count.saturating_sub(1) / 2 {
            return None;
        }
        let segments = Self::pair_count(nail_count, min_nail_distance)
            .checked_mul(Self::SQ_LINKS)?
            .checked_mul(size_of::<Segment<f32>>())?;
        let nails = nail_count.checked_mul(size_of::<N::Nail>())?;
        segments.checked_add(nails)
    }

    /// Number of nail pairs `get_anchors` visits; each pair yields `SQ_LINKS`
    /// segments.
    fn pair_count(nail_count: usize, min_nail_distance: usize) -> usize {
        (0..nail_count)
            .map(|big| {
                let dt_to_end = nail_count - big - 1;
                let start = min_nail_distance.saturating_sub(dt_to_end);
                let end = big.saturating_sub(min_nail_distance);
                end.saturating_sub(start)
            })
            .fold(0usize, usize::saturating_add)
    }

    /// Every segment as its two ends, `(big, small)`, in id order.
    fn get_anchors(
        nail_count: usize,
        min_nail_distance: usize,
    ) -> impl Iterator<Item = (Anchor, Anchor)> {
        (0..nail_count).flat_map(move |big| {
            let dt_to_end = nail_count - big - 1;
            let range = min_nail_distance.saturating_sub(dt_to_end)
                ..big.saturating_sub(min_nail_distance);
            range.flat_map(move |small| {
                N::links().flat_map(move |b_link| {
                    N::links().map(move |s_link| {
                        (
                            Anchor {
                                nail: big,
                                link: b_link,
                            },
                            Anchor {
                                nail: small,
                                link: s_link,
                            },
                        )
                    })
                })
            })
        })
    }

    /// Id of the segment between `a` and `b`.
    fn index_of(&self, a: Anchor, b: Anchor) -> Option<SegmentId> {
        let reversed = |anchor: Anchor| Anchor {
            nail: anchor.nail,
            link: self.shape.reversed(anchor.link),
        };
        let (mut big, mut small) = match a.nail.cmp(&b.nail) {
            std::cmp::Ordering::Less => (reversed(b), reversed(a)),
            std::cmp::Ordering::Equal => return None,
            std::cmp::Ordering::Greater => (a, b),
        };

        let cap = self.nail_count - (self.min_nail_distance + 1);
        let first = match big.nail.checked_sub(cap) {
            Some(diff) => {
                big.nail = cap;
                small.nail = small.nail.checked_sub(diff)?;
                diff * (cap - self.min_nail_distance)
            }
            None => 0,
        };

        let diff = big.nail.checked_sub(self.min_nail_distance)?;
        let index = first + diff * (diff - 1) / 2 + small.nail;
        Some(Self::SQ_LINKS * index + Self::LINKS * big.link.index() + small.link.index())
    }
}

impl<N: NailShape> Display for Ellipse<N> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ellipse, nail count: {}", self.nail_count)
    }
}

impl<N: NailShape> Board for Ellipse<N> {
    type Anchor = Anchor;

    #[inline]
    fn len(&self) -> usize {
        self.segments.len()
    }

    #[inline]
    fn segment(&self, id: SegmentId) -> &Segment<f32> {
        &self.segments[id]
    }

    #[inline]
    fn start(&self) -> Anchor {
        Anchor::default()
    }

    /// Every nail far enough, reached through any of its links.
    #[inline]
    fn degree(&self, _: &Anchor) -> usize {
        self.reach * Self::LINKS
    }

    fn neighbors<'a>(
        &'a self,
        from: &'a Anchor,
        range: Range<usize>,
    ) -> impl Iterator<Item = Candidate<'a, Anchor>> + 'a {
        range.map(move |k| {
            let mut nail = 1 + from.nail + self.min_nail_distance + k / Self::LINKS;
            if let Some(wrapped) = nail.checked_sub(self.nail_count) {
                nail = wrapped;
            }
            let to = Anchor {
                nail,
                link: Link((k % Self::LINKS) as u8),
            };
            let id = match self.index_of(*from, to) {
                Some(id) => id,
                None => panic!(
                    "no segment between {} and {}",
                    from, to
                ),
            };
            Candidate {
                id,
                // If this blows up, the culprit is `index_of`, not the caller.
                segment: &self.segments[id],
                anchor: Anchor {
                    nail,
                    link: self.shape.exit(to.link),
                },
            }
        })
    }

    #[inline]
    fn contains(&self, point: geometry::Point<f32>) -> bool {
        self.is_inside(point)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error<N> {
    #[error(transparent)]
    Nail(N),
    #[error("The minimum distance between nails must be smaller than {0}.")]
    Distancer(usize),
    #[error("The computation was cancelled.")]
    Cancelled,
    #[error("Not enough memory to build the board ({bytes} bytes).")]
    OutOfMemory { bytes: usize },
}

/// Reserves exactly `additional` elements, reporting failure as
/// [`Error::OutOfMemory`] instead of aborting.
fn try_reserve<T, E>(vec: &mut Vec<T>, additional: usize) -> Result<(), Error<E>> {
    vec.try_reserve_exact(additional)
        .map_err(|_| Error::OutOfMemory {
            bytes: additional.saturating_mul(size_of::<T>()),
        })
}

#[cfg(test)]
mod test {
    use string_art_nail_circular::Circular;
    use string_art_nail_point::Point;

    use super::*;

    pub fn test_ellipse<N: NailShape>(nails: N, nail_count: usize, nail_distance: usize) {
        let board =
            Ellipse::new(Rect::new(1000.0, 1000.0), nails, nail_count, nail_distance).unwrap();
        for (i, (a, b)) in Ellipse::<N>::get_anchors(nail_count, nail_distance).enumerate() {
            assert_eq!(
                board.index_of(a, b),
                Some(i),
                "wrong index for anchors {a} and {b}"
            );
        }

        let mut counter = vec![0; board.len()];
        for nail in 0..nail_count {
            for link in N::links() {
                let from = Anchor { nail, link };
                let degree = board.degree(&from);
                // Split in uneven ranges: every candidate is yielded once.
                let cut = degree / 3;
                for range in [0..cut, cut..degree] {
                    for candidate in board.neighbors(&from, range) {
                        assert!(candidate.id < board.len());
                        assert!(std::ptr::eq(
                            candidate.segment,
                            board.segment(candidate.id)
                        ));
                        counter[candidate.id] += 1;
                    }
                }
            }
        }
        assert!(counter.iter().all(|&c| c == 2));
    }

    #[test]
    pub fn test() {
        test_ellipse(Circular(0.5), 10, 1);
        test_ellipse(Point, 123, 1);
    }

    /// These bounds used to overflow instead of returning the error that the
    /// API already declared: `Distancer` was a dead variant.
    #[test]
    fn rejects_min_distance_too_large() {
        let result = Ellipse::new(Rect::new(10.0, 10.0), Point, 10, 5);
        assert!(matches!(result, Err(Error::Distancer(4))));
    }

    /// The estimate must match what `new` actually reserves, so callers can
    /// trust it to reject a configuration before building it.
    fn assert_estimate_matches<N: NailShape>(nails: N, nail_count: usize, min: usize) {
        let ellipse = Ellipse::new(Rect::new(100.0, 100.0), nails, nail_count, min).unwrap();
        let actual = ellipse.segments.capacity() * size_of::<Segment<f32>>()
            + ellipse.nails.capacity() * size_of::<N::Nail>();
        assert_eq!(ellipse.segments.len(), ellipse.segments.capacity());
        assert_eq!(
            ellipse.segments.len(),
            Ellipse::<N>::segment_count(nail_count, min)
        );
        assert_eq!(
            Ellipse::<N>::estimated_bytes(nail_count, min),
            Some(actual),
            "nails={nail_count} min={min}"
        );
    }

    #[test]
    fn estimated_bytes_matches_the_reservation() {
        for (count, min) in [(10, 1), (11, 5), (64, 3), (123, 1), (300, 40), (512, 20)] {
            assert_estimate_matches(Circular(0.5), count, min);
            assert_estimate_matches(Point, count, min);
        }
    }

    #[test]
    fn estimated_bytes_rejects_invalid_parameters() {
        assert_eq!(Ellipse::<Point>::estimated_bytes(10, 5), None);
        assert_eq!(Ellipse::<Circular>::estimated_bytes(0, 1), None);
    }

    #[test]
    fn stops_building_when_cancelled() {
        let cancel = AtomicBool::new(true);
        let result = Ellipse::new_with_cancel(Rect::new(100.0, 100.0), Point, 512, 10, &cancel);
        assert!(matches!(result, Err(Error::Cancelled)));
    }
}
