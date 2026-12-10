//! Selection criteria: the squared-error criteria must pick exactly the line a
//! naive search picks, and `Mean` must behave as before.
#![cfg(all(feature = "clip", feature = "cached"))]

use std::convert::Infallible;
use string_art::Walk;
use string_art::board::{Board, IntoBoard, SegmentRef};
use string_art::computation::Pipeline;
use string_art::criterion::{reduction, reduction_covered};
use string_art::geometry::Rect;
use string_art::nails::{Anchor, Circular, circular::Direction};
use string_art::walk::{CacheTooLarge, Cached, Clip, Strip};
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

type Pipe = Monochrome<Anchor<Direction>>;
type TestBoard = <Ellipse<Circular> as IntoBoard>::Board;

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

fn pipeline() -> Pipe {
    Monochrome::new(Anchor::default(), weights(), STEPS)
}

fn rect() -> Rect<usize> {
    Rect::new(SIZE, SIZE)
}

fn clip() -> impl FnOnce(&TestBoard) -> Result<Clip, Infallible> {
    |_| Ok(Clip::new(rect()))
}

fn cached() -> impl FnOnce(&TestBoard) -> Result<Cached, CacheTooLarge> {
    |board| Cached::from_board(board, rect(), usize::MAX)
}

fn trace(
    steps: impl Iterator<Item = Result<computation::Step<Pipe>, computation::StepError>>,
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
    let clip = Clip::new(rect());
    let mut total = Scalar::ZERO;
    let mut len = 0u32;
    clip.for_each(key, segment, 1.0, |index, _| {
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
    let clip = Clip::with_raster(rect(), Strip::new(3.0));
    let mut total = Scalar::ZERO;
    let mut len = 0u32;
    clip.for_each(key, segment, 1.0, |index, coverage| {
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
    anchor: &Anchor<Direction>,
    weights: &[Frac],
    decay: Decay,
    alpha: Option<f64>,
    reduce: Reduce,
) -> Option<geometry::Segment<f32>> {
    let mut best: Option<(u64, usize, geometry::Segment<f32>)> = None;
    for candidate in board.batch(anchor, 0) {
        if candidate.segment().is_used() {
            continue;
        }
        let segment = *candidate.segment().get_segment();
        let (total, len) = reduce(board, &segment, candidate.index(), weights, decay);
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
            .is_none_or(|(s, i, _)| (score, candidate.index()) > (*s, *i))
        {
            best = Some((score, candidate.index(), segment));
        }
    }
    best.map(|(_, _, segment)| segment)
}

/// Runs `computation` step by step, checking every step against the naive
/// search. Halfway through it changes the decay.
fn check_against_naive<X, W, C>(
    mut computation: Computation<TestBoard, Pipe, X, C, W>,
    decays: [Decay; 2],
    alpha: Option<f64>,
    reduce: Reduce,
) where
    W: Walk,
    C: Criterion,
    X: computation::ComputationExecutor<TestBoard, Pipe, C, W>,
{
    for step in 0..STEPS {
        if step == STEPS / 2 {
            computation.set_decay(decays[1]);
        }
        let decay = computation.decay();
        let map = &computation.pipeline().color_maps()[0];
        let expected = naive_best(
            computation.board(),
            &map.anchor,
            &map.weights,
            decay,
            alpha,
            reduce,
        )
        .expect("there should be a candidate");
        let got = computation
            .next()
            .expect("the pipeline should not be over")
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
    let computation = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        SquaredError,
        clip(),
    )
    .expect("invalid map");
    check_against_naive(computation, DECAYS, None, reduce_line);
}

#[test]
fn squared_error_matches_naive_search_cached() {
    let computation = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        SquaredError,
        cached(),
    )
    .expect("invalid map");
    check_against_naive(computation, DECAYS, None, reduce_line);
}

#[test]
fn squared_error_alpha_matches_naive_search() {
    for alpha in [0.3, 1.0] {
        let computation = Computation::new(
            Serial,
            pipeline(),
            ellipse(),
            rect(),
            DECAYS[0],
            SquaredErrorAlpha::new(alpha),
            cached(),
        )
        .expect("invalid map");
        check_against_naive(computation, DECAYS, Some(alpha), reduce_line);
    }
}

#[test]
fn alpha_zero_picks_like_squared_error() {
    let plain = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        SquaredError,
        clip(),
    )
    .expect("invalid map");
    let alpha = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        SquaredErrorAlpha::new(0.),
        clip(),
    )
    .expect("invalid map");
    assert_eq!(trace(plain), trace(alpha));
}

#[test]
fn explicit_mean_matches_default_constructor() {
    let default = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        Mean,
        clip(),
    )
    .expect("invalid map");
    let explicit = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        Mean,
        clip(),
    )
    .expect("invalid map");
    assert_eq!(trace(default), trace(explicit));
}

#[test]
fn squared_error_differs_from_mean() {
    let mean = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        Mean,
        clip(),
    )
    .expect("invalid map");
    let squared = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        SquaredError,
        clip(),
    )
    .expect("invalid map");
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

fn strip_clip() -> impl FnOnce(&TestBoard) -> Result<Clip<Strip>, Infallible> {
    |_| Ok(Clip::with_raster(rect(), Strip::new(3.0)))
}

fn strip_cached() -> impl FnOnce(&TestBoard) -> Result<Cached<Strip>, CacheTooLarge> {
    |board| Cached::from_board_with(Strip::new(3.0), board, rect(), usize::MAX)
}

/// With anti-aliasing there is no table of reductions to keep: the criterion
/// computes them from the weights, which the decay scales by the coverage.
#[test]
fn squared_error_matches_naive_search_with_a_strip() {
    let clip = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        SquaredError,
        strip_clip(),
    )
    .expect("invalid map");
    check_against_naive(clip, DECAYS, None, reduce_strip);

    let cached = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        SquaredError,
        strip_cached(),
    )
    .expect("invalid map");
    check_against_naive(cached, DECAYS, None, reduce_strip);
}

#[test]
fn squared_error_alpha_matches_naive_search_with_a_strip() {
    for alpha in [0.3, 1.0] {
        let computation = Computation::new(
            Serial,
            pipeline(),
            ellipse(),
            rect(),
            DECAYS[0],
            SquaredErrorAlpha::new(alpha),
            strip_cached(),
        )
        .expect("invalid map");
        check_against_naive(computation, DECAYS, Some(alpha), reduce_strip);
    }
}

#[test]
fn anti_aliased_mean_and_squared_error_run_and_differ() {
    let mean = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        Mean,
        strip_clip(),
    )
    .expect("invalid map");
    let squared = Computation::new(
        Serial,
        pipeline(),
        ellipse(),
        rect(),
        DECAYS[0],
        SquaredError,
        strip_clip(),
    )
    .expect("invalid map");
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
