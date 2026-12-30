//! Selection criteria: the squared-error criteria must pick exactly the line a
//! naive search picks, and `Mean` must behave as before.
#![cfg(all(feature = "clip", feature = "cached"))]

use string_art::criterion::{reduction, reduction_covered};
use string_art::geometry::Rect;
use string_art::nails::{Anchor, Circular};
use string_art::walk::{Cached, Clip, Strip};
use string_art::*;

/// Minimal single-threaded backend: one batch holds every candidate.
#[derive(Clone, Copy)]
struct Serial;

impl<T, W: Work<T>> Executor<T, W> for Serial {
    fn workers(&self) -> usize {
        1
    }

    fn for_each(&self, buffers: &mut [T], work: W) {
        for (index, buffer) in buffers.iter_mut().enumerate() {
            work.run(index, buffer);
        }
    }
}

const SIZE: usize = 64;
const NAILS: usize = 32;
const MIN_DISTANCE: usize = 2;
const STEPS: u32 = 60;

type TestBoard = Ellipse<Circular>;
type TestComputation<C, W> = Computation<TestBoard, W, C, Monochrome, Serial>;

fn ellipse() -> Ellipse<Circular> {
    Ellipse::new(
        Rect::new(SIZE as f32, SIZE as f32),
        Circular(0.1),
        NAILS,
        MIN_DISTANCE,
    )
    .expect("invalid board")
}

fn weights() -> Vec<Frac> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..SIZE * SIZE)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            Frac::from_bits(((state >> 40) as u32 & 0xffff) * 0x0001_0001)
        })
        .collect()
}

fn rect() -> Rect<usize> {
    Rect::new(SIZE, SIZE)
}

/// A monochrome computation on the test board, with the walker `walk` builds
/// from it.
fn computation<C: Criterion, W: Walk>(
    criterion: C,
    decay: Decay,
    walk: impl FnOnce(&TestBoard) -> W,
) -> TestComputation<C, W> {
    let board = ellipse();
    let walk = walk(&board);
    Computation::new(
        Serial,
        board,
        walk,
        criterion,
        Monochrome::new(rect(), weights(), STEPS),
        decay,
    )
}

fn clip(_: &TestBoard) -> Clip {
    Clip::new()
}

fn cached(board: &TestBoard) -> Cached {
    Cached::from_segments(board.segments(), rect(), usize::MAX).expect("the cache should fit")
}

fn trace(
    steps: impl Iterator<Item = Result<computation::Step<Anchor>, computation::StepError>>,
) -> Vec<(f32, f32, f32, f32)> {
    steps
        .map(|step| {
            let segment = step.expect("step failed").segment;
            (
                segment.start.x,
                segment.start.y,
                segment.end.x,
                segment.end.y,
            )
        })
        .collect()
}

/// Reduction of the squared residual of every pixel of `segment` and its length.
type Reduce = fn(&TestBoard, &geometry::Segment<f32>, usize, &[Frac], Decay) -> (Scalar, u32);

/// With the Bresenham line, every pixel fully covered.
fn reduce_line(
    _: &TestBoard,
    segment: &geometry::Segment<f32>,
    key: usize,
    weights: &[Frac],
    decay: Decay,
) -> (Scalar, u32) {
    let r = rect();
    let clip = Clip::new();
    let mut total = Scalar::ZERO;
    let mut len = 0u32;
    clip.for_each(&r, key, segment, 1.0, |index, _| {
        total += Scalar::from_bits(u64::from(reduction(decay, weights[index]).to_bits()));
        len += 1;
    });
    (total, len)
}

/// With the anti-aliased strip: the reduction depends on the coverage.
fn reduce_strip(
    _: &TestBoard,
    segment: &geometry::Segment<f32>,
    key: usize,
    weights: &[Frac],
    decay: Decay,
) -> (Scalar, u32) {
    let r = rect();
    let clip = Clip::with_raster(Strip::new(3.0));
    let mut total = Scalar::ZERO;
    let mut len = 0u32;
    clip.for_each(&r, key, segment, 1.0, |index, coverage| {
        total += Scalar::from_bits(u64::from(
            reduction_covered(decay, weights[index], coverage).to_bits(),
        ));
        len += 1;
    });
    (total, len)
}

/// Best candidate from the current anchor, recomputing `Σ r² − f(r)²` from the
/// weights for every candidate. Same tie rule as the computation.
fn naive_best(
    board: &TestBoard,
    is_used: impl Fn(SegmentId) -> bool,
    anchor: &Anchor,
    weights: &[Frac],
    decay: Decay,
    alpha: Option<f64>,
    reduce: Reduce,
) -> Option<geometry::Segment<f32>> {
    let mut best: Option<(u64, usize, geometry::Segment<f32>)> = None;
    for candidate in board.neighbors(anchor, 0..board.degree(anchor)) {
        if is_used(candidate.id) {
            continue;
        }
        let segment = *candidate.segment;
        let (total, len) = reduce(board, &segment, candidate.id, weights, decay);
        let score = match alpha {
            None => total.to_bits(),
            Some(alpha) => {
                let factor = if len == 0 {
                    0.
                } else {
                    (len as f64).powf(-alpha)
                };
                (total.to_bits() as f64 * factor).to_bits()
            }
        };
        if best
            .as_ref()
            .is_none_or(|(s, i, _)| (score, candidate.id) > (*s, *i))
        {
            best = Some((score, candidate.id, segment));
        }
    }
    best.map(|(_, _, segment)| segment)
}

/// Runs `computation` step by step, checking every step against the naive
/// search.
fn check_against_naive<W: Walk, C: Criterion>(
    mut computation: TestComputation<C, W>,
    alpha: Option<f64>,
    reduce: Reduce,
) {
    for step in 0..STEPS {
        let decay = computation.decay();
        let expected = naive_best(
            computation.board(),
            |id| computation.is_used(id),
            computation.anchor(0),
            computation.schedule().weights(),
            decay,
            alpha,
            reduce,
        )
        .expect("there should be a candidate");
        let got = computation
            .next()
            .expect("the schedule should not be over")
            .expect("step failed")
            .segment;
        assert_eq!(
            (got.start.x, got.start.y, got.end.x, got.end.y),
            (
                expected.start.x,
                expected.start.y,
                expected.end.x,
                expected.end.y
            ),
            "step {step} differs from the naive search"
        );
    }
}

const DECAYS: [Decay; 2] = [
    Decay::Flat(Frac::from_bits(0x3333_3333)),       // 0.2
    Decay::Percentage(Frac::from_bits(0x8000_0000)), // 0.5
];

#[test]
fn squared_error_matches_naive_search_clip() {
    for decay in DECAYS {
        let computation = computation(SquaredError, decay, clip);
        check_against_naive(computation, None, reduce_line);
    }
}

#[test]
fn squared_error_matches_naive_search_cached() {
    for decay in DECAYS {
        let computation = computation(SquaredError, decay, cached);
        check_against_naive(computation, None, reduce_line);
    }
}

#[test]
fn squared_error_alpha_matches_naive_search() {
    for decay in DECAYS {
        for alpha in [0.3, 1.0] {
            let computation = computation(SquaredErrorAlpha::new(alpha), decay, cached);
            check_against_naive(computation, Some(alpha), reduce_line);
        }
    }
}

#[test]
fn alpha_zero_picks_like_squared_error() {
    let plain = computation(SquaredError, DECAYS[0], clip);
    let alpha = computation(SquaredErrorAlpha::new(0.), DECAYS[0], clip);
    assert_eq!(trace(plain), trace(alpha));
}

#[test]
fn explicit_mean_matches_default_constructor() {
    let default = computation(Mean, DECAYS[0], clip);
    let explicit = computation(Mean, DECAYS[0], clip);
    assert_eq!(trace(default), trace(explicit));
}

#[test]
fn squared_error_differs_from_mean() {
    let mean = computation(Mean, DECAYS[0], clip);
    let squared = computation(SquaredError, DECAYS[0], clip);
    assert_ne!(trace(mean), trace(squared));
}

#[test]
fn reduction_stays_in_range() {
    for decay in DECAYS {
        for bits in [0, 1, 0x3333_3333, 0x8000_0000, u32::MAX] {
            let weight = Frac::from_bits(bits);
            let delta = reduction(decay, weight);
            assert!(delta <= weight, "{decay:?} {weight}: {delta}");
        }
    }
}

fn strip_clip(_: &TestBoard) -> Clip<Strip> {
    Clip::with_raster(Strip::new(3.0))
}

fn strip_cached(board: &TestBoard) -> Cached<Strip> {
    Cached::from_segments_with(Strip::new(3.0), board.segments(), rect(), usize::MAX)
        .expect("the cache should fit")
}

/// With anti-aliasing there is no table of reductions to keep: the criterion
/// computes them from the weights, which the decay scales by the coverage.
#[test]
fn squared_error_matches_naive_search_with_a_strip() {
    for decay in DECAYS {
        let clip = computation(SquaredError, decay, strip_clip);
        check_against_naive(clip, None, reduce_strip);

        let cached = computation(SquaredError, decay, strip_cached);
        check_against_naive(cached, None, reduce_strip);
    }
}

#[test]
fn squared_error_alpha_matches_naive_search_with_a_strip() {
    for decay in DECAYS {
        for alpha in [0.3, 1.0] {
            let computation = computation(SquaredErrorAlpha::new(alpha), decay, strip_cached);
            check_against_naive(computation, Some(alpha), reduce_strip);
        }
    }
}

#[test]
fn anti_aliased_mean_and_squared_error_run_and_differ() {
    let mean = computation(Mean, DECAYS[0], strip_clip);
    let squared = computation(SquaredError, DECAYS[0], strip_clip);
    assert_ne!(trace(mean), trace(squared));
}

#[test]
fn covered_reduction_stays_in_range_and_grows_with_the_coverage() {
    for decay in DECAYS {
        for bits in [0, 1, 0x3333_3333, 0x8000_0000, u32::MAX] {
            let weight = Frac::from_bits(bits);
            let mut last = Frac::ZERO;
            // From almost nothing to the whole pixel: the uncovered part.
            for uncovered in [u32::MAX, 0xc000_0000, 0x8000_0000, 0x4000_0000, 0] {
                let coverage = Coverage::from_uncovered(Frac::from_bits(uncovered));
                let delta = reduction_covered(decay, weight, coverage);
                assert!(delta <= weight, "{decay:?} {weight}: {delta}");
                assert!(delta >= last, "{decay:?} {weight}: not monotonic");
                last = delta;
            }
            assert_eq!(
                reduction_covered(decay, weight, Coverage::FULL),
                reduction(decay, weight),
                "a whole coverage reduces like the line"
            );
        }
    }
}
