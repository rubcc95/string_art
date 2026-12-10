//! `Clip` and `Cached` must visit the same pixels and produce the same steps.
#![cfg(all(feature = "clip", feature = "cached"))]

use std::convert::Infallible;
use string_art::Walk;
use string_art::board::{Board, IntoBoard};
use string_art::computation::{ColorMap, ComputationExecutor, Pipeline};
use string_art::geometry::Rect;
use string_art::nails::{Anchor, Circular, circular::Direction};
use string_art::walk::{Cached, Clip, Strip};
use string_art::{
    Computation, Coverage, Criterion, Decay, Ellipse, Executor, Frac, Mean, Monochrome, Scalar,
    Work, scalar_from_frac,
};

/// Minimal single-threaded backend, so the test does not need `string_art_serial`.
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
const STEPS: u32 = 40;

fn ellipse() -> Ellipse<Circular> {
    Ellipse::new(
        Rect::new(SIZE as f32, SIZE as f32),
        Circular(0.1),
        NAILS,
        MIN_DISTANCE,
    )
    .expect("invalid board")
}

fn board() -> <Ellipse<Circular> as IntoBoard>::Board {
    ellipse().into_board(1)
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

fn segments(
    board: &<Ellipse<Circular> as IntoBoard>::Board,
) -> Vec<(usize, string_art::geometry::Segment<f32>)> {
    let mut out = Vec::new();
    let mut index = 0;
    while let Some(segment) = board.get_segment(index) {
        out.push((index, *segment.get_segment()));
        index += 1;
    }
    out
}

/// The index and the coverage of every pixel `walk` visits.
fn pixels<W: Walk>(
    walk: &W,
    key: usize,
    segment: &string_art::geometry::Segment<f32>,
    width: f32,
) -> Vec<(usize, Coverage)> {
    let mut out = Vec::new();
    walk.for_each(key, segment, width, |index, coverage| {
        out.push((index, coverage))
    });
    out
}

/// `Σ coverage.weigh(value)` along `segment`.
fn sum<W: Walk>(
    walk: &W,
    key: usize,
    segment: &string_art::geometry::Segment<f32>,
    width: f32,
    values: &[Frac],
) -> Scalar {
    let mut total = Scalar::ZERO;
    walk.for_each(key, segment, width, |index, coverage| {
        total += scalar_from_frac(coverage.weigh(values[index]));
    });
    total
}

/// Every result is a fold over the pixels: if `Clip` and `Cached` visit the
/// same ones with the same coverage, they agree on everything.
#[test]
fn clip_and_cached_visit_the_same_pixels() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let segments = segments(&board);

    let clip = Clip::new(rect);
    let cached = Cached::from_board(&board, rect, usize::MAX).expect("the cache should fit");

    for (key, segment) in &segments {
        let visited = pixels(&clip, *key, segment, 1.0);
        assert!(
            visited
                .iter()
                .all(|&(_, coverage)| coverage == Coverage::FULL)
        );
        assert_eq!(
            visited,
            pixels(&cached, *key, segment, 1.0),
            "segment {key} visits other pixels"
        );
    }
}

#[test]
fn cache_budget_is_enforced_before_allocating() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let error = Cached::from_board(&board, rect, 16).expect_err("16 bytes cannot fit");
    assert!(error.needed > 16);

    let estimate = Cached::estimate(&board);
    let cache = Cached::from_board(&board, rect, usize::MAX).expect("the cache should fit");
    assert!(estimate >= cache.bytes());
}

#[test]
fn cached_computation_matches_clip() {
    let rect = Rect::new(SIZE, SIZE);
    let decay = Decay::Flat(Frac::from_num(0.2));

    let pipeline = || -> Monochrome<Anchor<Direction>> {
        Monochrome::new(Anchor::default(), weights(), STEPS)
    };
    let trace = |steps: Vec<string_art::computation::Step<Monochrome<Anchor<Direction>>>>| {
        steps
            .into_iter()
            .map(|step| {
                (
                    step.anchor.idx,
                    usize::from(step.anchor.link),
                    step.segment.start.x,
                    step.segment.start.y,
                )
            })
            .collect::<Vec<_>>()
    };

    let clip = Computation::new(Serial, pipeline(), ellipse(), rect, decay, Mean, |_| {
        Ok::<_, Infallible>(Clip::new(rect))
    })
    .expect("invalid map");
    let clip_steps: Vec<_> = clip.map(|step| step.expect("step failed")).collect();

    let cached = Computation::new(Serial, pipeline(), ellipse(), rect, decay, Mean, |board| {
        Cached::from_board(board, rect, 64 * 1024 * 1024)
    })
    .expect("the cache should fit");
    let cached_steps: Vec<_> = cached.map(|step| step.expect("step failed")).collect();

    assert_eq!(clip_steps.len(), cached_steps.len());
    assert_eq!(trace(clip_steps), trace(cached_steps));
}

// ---------------------------------------------------------------------------
// Anti-aliasing: `Strip` rasters, and the width that reaches the walker.
// ---------------------------------------------------------------------------

const WIDTHS: [f32; 5] = [0.3, 1.0, 1.7, 2.0, 3.0];

fn strip() -> Strip {
    Strip::new(3.0)
}

type StripClip = Clip<Strip>;
type StripCached = Cached<Strip>;

fn strip_walkers(board: &TestBoard, rect: Rect<usize>) -> (StripClip, StripCached) {
    (
        Clip::with_raster(rect, strip()),
        Cached::from_board_with(strip(), board, rect, usize::MAX).expect("the cache should fit"),
    )
}

type TestBoard = <Ellipse<Circular> as IntoBoard>::Board;

#[test]
fn only_the_strip_covers_in_part() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let segments = segments(&board);
    let (clip, _) = strip_walkers(&board, rect);
    let line = Clip::new(rect);

    let mut line_partial = false;
    let mut strip_partial = false;
    for (key, segment) in &segments {
        line.for_each(*key, segment, 2.0, |_, c| line_partial |= c != Coverage::FULL);
        clip.for_each(*key, segment, 2.0, |_, c| strip_partial |= c != Coverage::FULL);
    }
    assert!(!line_partial);
    assert!(strip_partial);
}

#[test]
fn strip_clip_and_cached_visit_the_same_pixels() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let segments = segments(&board);
    let (clip, cached) = strip_walkers(&board, rect);

    for width in WIDTHS {
        for (key, segment) in &segments {
            let visited = pixels(&clip, *key, segment, width);
            assert!(
                visited
                    .iter()
                    .all(|&(_, coverage)| coverage.mass() > Scalar::ZERO)
            );
            assert_eq!(
                visited,
                pixels(&cached, *key, segment, width),
                "segment {key}, width {width}"
            );
        }
    }
}

#[test]
fn a_decay_never_raises_the_energy_and_a_thinner_thread_takes_less() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let segments = segments(&board);
    let (clip, _) = strip_walkers(&board, rect);
    let decay = Decay::Flat(Frac::from_num(0.2));

    let (key, segment) = &segments[segments.len() / 2];
    let mut thin = weights();
    let mut thick = weights();
    Mean.apply(&clip, *key, segment, 0.4, &mut thin, &mut (), decay);
    Mean.apply(&clip, *key, segment, 3.0, &mut thick, &mut (), decay);

    let before = weights();
    let drop = |after: &[Frac]| {
        before
            .iter()
            .zip(after)
            .map(|(b, a)| {
                assert!(a <= b);
                scalar(*b) - scalar(*a)
            })
            .fold(Scalar::ZERO, |total, d| total + d)
    };
    assert!(drop(&thin) > Scalar::ZERO);
    assert!(drop(&thin) < drop(&thick));
}

fn scalar(frac: Frac) -> Scalar {
    Scalar::from_bits(u64::from(frac.to_bits()))
}

#[test]
fn the_width_changes_the_result_without_rebuilding_the_cache() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let segments = segments(&board);
    let (_, cached) = strip_walkers(&board, rect);
    let ones = vec![Frac::from_num(0.5); SIZE * SIZE];

    // Long, away from the borders: the mass of the thread is `width * length`.
    let (key, segment) = segments
        .iter()
        .max_by(|(_, a), (_, b)| length(a).total_cmp(&length(b)))
        .unwrap();
    let len = length(segment);
    let mut last = Scalar::ZERO;
    for width in [0.5f32, 1.0, 2.0, 3.0] {
        let total = sum(&cached, *key, segment, width, &ones);
        let expected = 0.5 * f64::from(width) * f64::from(len);
        let got: f64 = total.to_num();
        assert!(total > last, "a wider thread should weigh more");
        assert!(
            (got - expected).abs() < 0.08 * expected + 1.0,
            "width {width}: {got} vs {expected}"
        );
        last = total;
    }
}

fn length(segment: &string_art::geometry::Segment<f32>) -> f32 {
    (segment.end.x - segment.start.x).hypot(segment.end.y - segment.start.y)
}

#[test]
fn the_line_ignores_the_width() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let segments = segments(&board);
    let clip = Clip::new(rect);
    let cached = Cached::from_board(&board, rect, usize::MAX).expect("the cache should fit");

    for (key, segment) in &segments {
        for width in [0.1f32, 3.0, 40.0] {
            assert_eq!(
                pixels(&clip, *key, segment, width),
                pixels(&clip, *key, segment, 1.0)
            );
            assert_eq!(
                pixels(&cached, *key, segment, width),
                pixels(&cached, *key, segment, 1.0)
            );
        }
    }
}

type Pipe = Monochrome<Anchor<Direction>>;

/// A pipeline that draws with a thread of a given width.
struct Wide(Pipe, f32);

impl Iterator for Wide {
    type Item = <Pipe as Iterator>::Item;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl Pipeline for Wide {
    type Anchor = <Pipe as Pipeline>::Anchor;
    type Color = <Pipe as Pipeline>::Color;
    type Index = <Pipe as Pipeline>::Index;

    fn color_map(&self, index: &Self::Index) -> &ColorMap<Self::Anchor, Self::Color> {
        self.0.color_map(index)
    }

    fn color_map_mut(&mut self, index: &Self::Index) -> &mut ColorMap<Self::Anchor, Self::Color> {
        self.0.color_map_mut(index)
    }

    fn color_maps(&self) -> &[ColorMap<Self::Anchor, Self::Color>] {
        self.0.color_maps()
    }

    fn color_maps_mut(&mut self) -> &mut [ColorMap<Self::Anchor, Self::Color>] {
        self.0.color_maps_mut()
    }

    fn width(&self, _: usize) -> f32 {
        self.1
    }
}

/// The end points of every step.
type Trace = Vec<(f32, f32, f32, f32)>;

/// The steps and the final weights of a run with a thread of `width`.
fn run<W, E>(
    width: f32,
    decay: Decay,
    make_walk: impl FnOnce(&TestBoard) -> Result<W, E>,
) -> (Trace, Vec<Frac>)
where
    W: Walk,
    E: std::fmt::Debug,
    Serial: ComputationExecutor<TestBoard, Wide, Mean, W>,
{
    let rect = Rect::new(SIZE, SIZE);
    let pipeline = Wide(Monochrome::new(Anchor::default(), weights(), STEPS), width);
    let mut computation =
        Computation::new(Serial, pipeline, ellipse(), rect, decay, Mean, make_walk)
            .expect("invalid map");
    let mut trace = Vec::new();
    for _ in 0..STEPS {
        let segment = computation
            .next()
            .expect("the pipeline should not be over")
            .expect("step failed")
            .segment;
        trace.push((
            segment.start.x,
            segment.start.y,
            segment.end.x,
            segment.end.y,
        ));
    }
    let weights = computation.pipeline().color_maps()[0].weights.clone();
    (trace, weights)
}

const RUN_DECAYS: [Decay; 2] = [
    Decay::Flat(Frac::from_bits(0x3333_3333)),
    Decay::Percentage(Frac::from_bits(0x8000_0000)),
];

#[test]
fn the_width_of_the_pipeline_reaches_the_strip() {
    let rect = Rect::new(SIZE, SIZE);
    for decay in RUN_DECAYS {
        let make = |_: &TestBoard| Ok::<_, Infallible>(Clip::with_raster(rect, strip()));
        let thin = run(0.4, decay, make);
        let thick = run(3.0, decay, make);
        assert_ne!(thin.1, thick.1, "the weights should depend on the width");
    }
}

#[test]
fn the_width_of_the_pipeline_does_not_reach_the_line() {
    let rect = Rect::new(SIZE, SIZE);
    for decay in RUN_DECAYS {
        let make = |_: &TestBoard| Ok::<_, Infallible>(Clip::new(rect));
        assert_eq!(run(0.4, decay, make), run(3.0, decay, make));
        assert_eq!(run(1.0, decay, make), run(7.5, decay, make));
    }
}

#[test]
fn strip_computation_matches_between_clip_and_cached() {
    let rect = Rect::new(SIZE, SIZE);
    for decay in RUN_DECAYS {
        for width in [0.4f32, 1.0, 2.5] {
            let clip = run(width, decay, |_| {
                Ok::<_, Infallible>(Clip::with_raster(rect, strip()))
            });
            let cached = run(width, decay, |board| {
                Cached::from_board_with(strip(), board, rect, 64 * 1024 * 1024)
            });
            assert_eq!(clip, cached, "width {width}");
        }
    }
}

#[test]
fn strip_cache_is_larger_and_budgeted() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let line = Cached::from_board(&board, rect, usize::MAX).unwrap();
    let wide = Cached::from_board_with(strip(), &board, rect, usize::MAX).unwrap();
    assert!(wide.bytes() > line.bytes());
    let estimate = Cached::estimate_with(&strip(), &board);
    assert!(estimate >= wide.bytes());
    let error = Cached::from_board_with(strip(), &board, rect, 16).expect_err("16 bytes");
    assert!(error.needed > 16);
}

#[test]
fn a_strip_cache_serves_thinner_threads() {
    // A cache built for 3 px read with a thinner thread gives what that thread
    // covers: the pixels it stops before are not visited.
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let segments = segments(&board);
    let cached = Cached::from_board_with(Strip::new(3.0), &board, rect, usize::MAX)
        .expect("the cache should fit");
    let clip = Clip::with_raster(rect, Strip::new(3.0));
    for width in [0.2f32, 0.7, 1.5] {
        for (key, segment) in &segments {
            let visited = pixels(&cached, *key, segment, width);
            assert!(
                visited
                    .iter()
                    .all(|&(_, coverage)| coverage.mass() > Scalar::ZERO)
            );
            assert_eq!(
                pixels(&clip, *key, segment, width),
                visited,
                "segment {key}, width {width}"
            );
        }
    }
}
