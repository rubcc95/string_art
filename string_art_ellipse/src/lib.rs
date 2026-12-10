mod internal;

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use string_art_core::board::{self, Segment};
use string_art_core::geometry::{self, Rect};
use string_art_core::nails::{self, Anchor, Handle as _};

/// How often the cancellation flag is checked while the segments are built.
const CANCEL_CHECK_INTERVAL: usize = 1024;

#[derive(Debug, Clone)]
pub struct Ellipse<N: nails::Builder> {
    segments: Vec<Segment>,
    /// Rectangle the ellipse is inscribed in.
    rect: Rect<f32>,
    handle: N::Handle,
    min_nail_distance: usize,
    nail_count: usize,
    // Not read after construction, but kept as part of the board
    // state. If a consumer needs it, an accessor will be added.
    #[allow(dead_code)]
    nails: Vec<N::Nail>,
}

impl<N: nails::Builder> Ellipse<N> {
    pub fn new(
        rect: Rect<f32>,
        nail_builder: N,
        nail_count: usize,
        min_nail_distance: usize,
    ) -> Result<Self, Error<N::Error>> {
        static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);
        Self::new_with_cancel(
            rect,
            nail_builder,
            nail_count,
            min_nail_distance,
            &NEVER_CANCEL,
        )
    }

    /// Builds the ellipse, periodically checking `cancel`. When the flag is
    /// raised, the partially built board is dropped and [`Error::Cancelled`] is
    /// returned.
    pub fn new_with_cancel(
        rect: Rect<f32>,
        nail_builder: N,
        nail_count: usize,
        min_nail_distance: usize,
        cancel: &AtomicBool,
    ) -> Result<Self, Error<N::Error>> {
        // The bound is not optional: `into_board` computes `nail_count - 2 * min - 1`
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
            nail_builder.create_nail(
                geometry::Point {
                    x: 0.5 * rect.width * (1.0 + theta.cos()),
                    y: 0.5 * rect.height * (1.0 + theta.sin()),
                },
                theta,
            )
        }));

        let nails_view = nails.as_slice();
        let builder = &nail_builder;

        // Exact number of segments the iterator below will produce. Reserving
        // once avoids repeated reallocations of a potentially huge vector.
        let capacity = Self::pair_count(nail_count, min_nail_distance)
            .saturating_mul(<N::Links as nails::Links>::SQ_LEN);
        let mut segments = Vec::new();
        try_reserve(&mut segments, capacity)?;
        for (created, (big, small)) in Self::get_anchors(nail_count, min_nail_distance).enumerate()
        {
            if created % CANCEL_CHECK_INTERVAL == 0 && cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let segment = builder
                .create_segment(
                    (&nails_view[small.idx], small.link),
                    (&nails_view[big.idx], big.link),
                )
                .map_err(Error::Nail)?;
            segments.push(segment.into());
        }

        let this = Self {
            segments,
            rect,
            handle: nail_builder.anchor_builder(),
            min_nail_distance,
            nail_count,
            nails,
        };
        #[cfg(debug_assertions)]
        Self::debug_assert_links(&this.handle);
        Ok(this)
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

    /// Verifies once, and only in debug, the `Links` contract: that the
    /// iterator yields `LEN` links and that `Handle::index_of` numbers them from
    /// `0` to `LEN - 1` without repeats. It is the check that replaces the old
    /// `unsafe trait` promise.
    #[cfg(debug_assertions)]
    fn debug_assert_links(handle: &N::Handle) {
        let links: Vec<_> = N::LINKS.into_iter().collect();
        assert_eq!(
            links.len(),
            <N::Links as nails::Links>::LEN,
            "The `Links` iterator yields a different number of links than `LEN`"
        );
        let mut seen = vec![false; links.len()];
        for link in &links {
            let idx = handle.index_of(link);
            assert!(
                idx < seen.len() && !seen[idx],
                "`Handle::index_of` must number the links from 0 to LEN - 1 without repeats; returned {idx} with LEN = {}",
                seen.len()
            );
            seen[idx] = true;
        }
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
            .checked_mul(<N::Links as nails::Links>::SQ_LEN)?
            .checked_mul(size_of::<Segment>())?;
        let nails = nail_count.checked_mul(size_of::<N::Nail>())?;
        segments.checked_add(nails)
    }

    /// Number of nail pairs `get_anchors` visits; each pair yields `SQ_LEN`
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

    fn get_anchors(
        nail_count: usize,
        min_nail_distance: usize,
    ) -> impl Iterator<Item = (nails::Anchor<N::Link>, nails::Anchor<N::Link>)> {
        (0..nail_count)
            .into_iter()
            .map(move |big| {
                let dt_to_end = nail_count - big - 1; //1
                let range = min_nail_distance.saturating_sub(dt_to_end) //0..499
                    ..big.saturating_sub(min_nail_distance);
                range.into_iter().flat_map(move |small| {
                    N::LINKS.into_iter().flat_map(move |b_link| {
                        N::LINKS.into_iter().map(move |s_link| {
                            (
                                Anchor {
                                    idx: big,
                                    link: b_link.clone(),
                                },
                                Anchor {
                                    idx: small,
                                    link: s_link,
                                },
                            )
                        })
                    })
                })
            })
            .flatten()
    }

    fn index_of(&self, a: nails::Anchor<N::Link>, b: nails::Anchor<N::Link>) -> Option<usize> {
        let (mut big, mut small) = match a.idx.cmp(&b.idx) {
            std::cmp::Ordering::Less => (self.handle.reversed(b), self.handle.reversed(a)),
            std::cmp::Ordering::Equal => return None,
            std::cmp::Ordering::Greater => (a, b),
        };

        let cap = self.nail_count - (self.min_nail_distance + 1); //479
        let first = match big.idx.checked_sub(cap) {
            // 1
            Some(diff) => {
                big.idx = cap;
                small.idx = small.idx.checked_sub(diff)?;
                diff * (cap - self.min_nail_distance)
            }
            None => 0,
        };

        let diff = big.idx.checked_sub(self.min_nail_distance)?; // 1
        let index = first + diff * (diff - 1) / 2 + small.idx;
        Some(
            <N::Links as nails::Links>::SQ_LEN * index
                + <N::Links as nails::Links>::LEN * self.handle.index_of(&big.link)
                + self.handle.index_of(&small.link),
        )
    }
}

struct SegmentRef<'a, N: nails::Builder> {
    segment: &'a Segment,
    next_anchor: nails::Anchor<N::Link>,
    index: usize,
}

impl<'a, N: nails::Builder> board::SegmentRef for SegmentRef<'a, N> {
    type Anchor = nails::Anchor<N::Link>;

    fn segment(&self) -> &Segment {
        self.segment
    }

    fn index(&self) -> usize {
        self.index
    }

    fn anchor(&self) -> Self::Anchor {
        self.next_anchor.clone()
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
    use string_art_core::board::{Board, IntoBoard, SegmentRef};
    use string_art_core::nails::Handle;
    use string_art_nail_circular::Circular;
    use string_art_nail_point::Point;

    use super::*;
    use internal::EllipseBoard;

    /// Debug helper just for these tests. It used to live in
    /// `nails::anchor::Debugger`, but it is not part of the public API.
    struct Debugger<'a, H, L> {
        handle: &'a H,
        anchor: &'a Anchor<L>,
    }

    impl<H: Handle> core::fmt::Debug for Debugger<'_, H, H::Link> {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Anchor")
                .field("idx", &self.anchor.idx)
                .field("link", &self.handle.index_of(&self.anchor.link))
                .finish()
        }
    }

    pub fn test_ellipse<N: nails::Builder>(
        nails: N,
        nail_count: usize,
        nail_distance: usize,
        batches: usize,
    ) {
        let ellipse =
            Ellipse::new(Rect::new(1000.0, 1000.0), nails, nail_count, nail_distance).unwrap();
        let board = ellipse.into_board(batches);
        let mut i = 0;
        for (a, b) in Ellipse::<N>::get_anchors(nail_count, nail_distance) {
            match board.index_of(a.clone(), b.clone()) {
                Some(index) => {
                    assert_eq!(
                        i,
                        index,
                        "Expected index {}, but got {} for anchors: {:?} and {:?}",
                        i,
                        index,
                        Debugger {
                            handle: &board.handle,
                            anchor: &a
                        },
                        Debugger {
                            handle: &board.handle,
                            anchor: &b
                        }
                    );
                    i += 1;
                }
                None => panic!(
                    "Failed to get index for anchors: {:?} and {:?}",
                    Debugger {
                        handle: &board.handle,
                        anchor: &a
                    },
                    Debugger {
                        handle: &board.handle,
                        anchor: &b
                    }
                ),
            }
        }
        let mut counter = vec![0; board.segments.len()];

        for anchor_idx in 0..nail_count {
            for link in N::LINKS.into_iter() {
                for batch_idx in 0..batches {
                    for item in EllipseBoard::batch(
                        &board,
                        &Anchor {
                            idx: anchor_idx,
                            link: link.clone(),
                        },
                        batch_idx,
                    ) {
                        let i = SegmentRef::index(&item);
                        let anchor = SegmentRef::anchor(&item);
                        assert!(
                            board.segments.len() > i,
                            "Overflow range from: ({}), to: ({}) -> {}. (Max value expected: {})",
                            anchor_idx,
                            anchor.idx,
                            i,
                            board.segments.len()
                        );
                        counter[i] += 1;
                    }
                }
            }
        }
        assert!(counter.iter().all(|&c| c == 2));
    }

    #[test]
    pub fn test() {
        test_ellipse(Circular(0.5), 10, 1, 4);
        test_ellipse(Point, 123, 1, 10);
    }

    /// These bounds used to overflow `into_board` instead of returning the error
    /// that the API already declared: `Distancer` was a dead variant.
    #[test]
    fn rejects_min_distance_too_large() {
        let result = Ellipse::new(Rect::new(10.0, 10.0), Point, 10, 5);
        assert!(matches!(result, Err(Error::Distancer(4))));
    }

    /// The estimate must match what `new` actually reserves, so callers can
    /// trust it to reject a configuration before building it.
    fn assert_estimate_matches<N: nails::Builder>(nails: N, nail_count: usize, min: usize) {
        let ellipse = Ellipse::new(Rect::new(100.0, 100.0), nails, nail_count, min).unwrap();
        let actual = ellipse.segments.capacity() * size_of::<Segment>()
            + ellipse.nails.capacity() * size_of::<N::Nail>();
        assert_eq!(ellipse.segments.len(), ellipse.segments.capacity());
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
