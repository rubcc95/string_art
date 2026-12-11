//! `Clip` and `Cached` must visit the same pixels and produce the same steps.
#![cfg(all(feature = "clip", feature = "cached"))]

use string_art::geometry::Rect;
use string_art::nails::Circular;
use string_art::walk::{Cached, Clip, Strip};
use string_art::{
    Black, Board, Computation, Coverage, Decay, Ellipse, Executor, Frac, Layer, Layers, Mean,
    Monochrome, Scalar, Walk, Work, scalar_from_frac,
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

type TestBoard = Ellipse<Circular>;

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

fn board() -> TestBoard {
    ellipse()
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

fn segments(board: &TestBoard) -> Vec<(usize, string_art::geometry::Segment<f32>)> {
    board.segments().copied().enumerate().collect()
}

fn cache(board: &TestBoard, rect: Rect<usize>, max_bytes: usize) -> Cached {
    Cached::from_segments(board.segments(), rect, max_bytes).expect("the cache should fit")
}

fn strip_cache(board: &TestBoard, rect: Rect<usize>, max_bytes: usize) -> Cached<Strip> {
    Cached::from_segments_with(strip(), board.segments(), rect, max_bytes)
        .expect("the cache should fit")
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
    let cached = cache(&board, rect, usize::MAX);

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
    let error = Cached::from_segments(board.segments(), rect, 16).expect_err("16 bytes cannot fit");
    assert!(error.needed > 16);

    let estimate = Cached::estimate(board.segments());
    let cache = cache(&board, rect, usize::MAX);
    assert!(estimate >= cache.bytes());
}

#[test]
fn cached_computation_matches_clip() {
    let rect = Rect::new(SIZE, SIZE);
    let decay = Decay::Flat(Frac::from_num(0.2));

    let layers = || Monochrome::layers(rect, weights()).expect("invalid map");
    let trace = |steps: Vec<string_art::computation::Step<string_art::nails::Anchor>>| {
        steps
            .into_iter()
            .map(|step| {
                (
                    step.anchor.nail,
                    step.anchor.link.index(),
                    step.segment.start.x,
                    step.segment.start.y,
                )
            })
            .collect::<Vec<_>>()
    };

    let clip = Computation::new(
        Serial,
        ellipse(),
        Clip::new(rect),
        Mean,
        layers(),
        Monochrome::new(STEPS),
        decay,
    );
    let clip_steps: Vec<_> = clip.map(|step| step.expect("step failed")).collect();

    let board = ellipse();
    let walk = cache(&board, rect, 64 * 1024 * 1024);
    let cached = Computation::new(
        Serial,
        board,
        walk,
        Mean,
        layers(),
        Monochrome::new(STEPS),
        decay,
    );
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
        strip_cache(board, rect, usize::MAX),
    )
}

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
    let wear = |width: f32| {
        let mut weights = weights();
        clip.for_each(*key, segment, width, |index, coverage| {
            weights[index] = decay.apply(weights[index], coverage);
        });
        weights
    };
    let thin = wear(0.4);
    let thick = wear(3.0);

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
    let cached = cache(&board, rect, usize::MAX);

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

/// The end points of every step.
type Trace = Vec<(f32, f32, f32, f32)>;

/// The steps and the final weights of a run with a thread of `width`.
fn run<W: Walk>(width: f32, decay: Decay, walk: impl FnOnce(&TestBoard) -> W) -> (Trace, Vec<Frac>) {
    let rect = Rect::new(SIZE, SIZE);
    let board = ellipse();
    let walk = walk(&board);
    let layers: Layers<Black> =
        Layers::new(rect, [Layer::new(Black, weights()).with_width(width)]).expect("invalid map");
    let mut computation =
        Computation::new(Serial, board, walk, Mean, layers, Monochrome::new(STEPS), decay);
    let mut trace = Vec::new();
    for _ in 0..STEPS {
        let segment = computation
            .next()
            .expect("the schedule should not be over")
            .expect("step failed")
            .segment;
        trace.push((
            segment.start.x,
            segment.start.y,
            segment.end.x,
            segment.end.y,
        ));
    }
    let weights = computation.layers().weights(0).to_vec();
    (trace, weights)
}

const RUN_DECAYS: [Decay; 2] = [
    Decay::Flat(Frac::from_bits(0x3333_3333)),
    Decay::Percentage(Frac::from_bits(0x8000_0000)),
];

#[test]
fn the_width_of_the_layer_reaches_the_strip() {
    let rect = Rect::new(SIZE, SIZE);
    for decay in RUN_DECAYS {
        let make = |_: &TestBoard| Clip::with_raster(rect, strip());
        let thin = run(0.4, decay, make);
        let thick = run(3.0, decay, make);
        assert_ne!(thin.1, thick.1, "the weights should depend on the width");
    }
}

#[test]
fn the_width_of_the_layer_does_not_reach_the_line() {
    let rect = Rect::new(SIZE, SIZE);
    for decay in RUN_DECAYS {
        let make = |_: &TestBoard| Clip::new(rect);
        assert_eq!(run(0.4, decay, make), run(3.0, decay, make));
        assert_eq!(run(1.0, decay, make), run(7.5, decay, make));
    }
}

#[test]
fn strip_computation_matches_between_clip_and_cached() {
    let rect = Rect::new(SIZE, SIZE);
    for decay in RUN_DECAYS {
        for width in [0.4f32, 1.0, 2.5] {
            let clip = run(width, decay, |_| Clip::with_raster(rect, strip()));
            let cached = run(width, decay, |board| strip_cache(board, rect, 64 * 1024 * 1024));
            assert_eq!(clip, cached, "width {width}");
        }
    }
}

#[test]
fn strip_cache_is_larger_and_budgeted() {
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let line = cache(&board, rect, usize::MAX);
    let wide = strip_cache(&board, rect, usize::MAX);
    assert!(wide.bytes() > line.bytes());
    let estimate = Cached::estimate_with(&strip(), board.segments());
    assert!(estimate >= wide.bytes());
    let error = Cached::from_segments_with(strip(), board.segments(), rect, 16)
        .expect_err("16 bytes");
    assert!(error.needed > 16);
}

#[test]
fn a_strip_cache_serves_thinner_threads() {
    // A cache built for 3 px read with a thinner thread gives what that thread
    // covers: the pixels it stops before are not visited.
    let board = board();
    let rect = Rect::new(SIZE, SIZE);
    let segments = segments(&board);
    let cached = strip_cache(&board, rect, usize::MAX);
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
