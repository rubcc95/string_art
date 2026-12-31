//! Microbenchmark for the pixel walkers.
//!
//! It compares the two shipped strategies against the ideal free function with
//! the same loop shape:
//!
//! * `ideal`  — `Rect::for_each_pixel_index_in_segment` with the arithmetic
//!   written inline. It is the reference.
//! * `clip`   — [`Clip`], which walks each segment on demand.
//! * `cached` — [`Cached`], which reads a precomputed pixel list.
//!
//! The three must produce the same checksum; the benchmark aborts otherwise.
//!
//! The walkers take the width of the thread on every call. `Clip<Line>` and
//! `Cached<Line>` ignore it, and must cost what they did before it existed:
//! compare their rows (and their speedup against `ideal`, which does not go
//! through the `Walk` trait) with a run of the commit before the width, and
//! with `legacy cached`, the loop of the cache before the width, run in the
//! same process.
//!
//! Rows within ~7% of each other are not told apart by a plain run: where the
//! linker places the hot loop changes its speed, and any change elsewhere in
//! the crate moves it. To compare code, not placement, align every loop:
//!
//! ```sh
//! RUSTFLAGS="-C llvm-args=-align-loops=64" cargo bench -p string_art --bench walk
//! ```
//!
//! The anti-aliased walkers (`Clip<Strip>`, `Cached<Strip>`) are benched too,
//! for a few widths, to see what the coverage costs. Their `ns/px` is per
//! pixel of the Bresenham line, so the extra cost shows directly. Every width
//! gets its own strip (`Strip::new(width)`), as a computation with a single
//! thread width would build it, through the three operations of the search:
//!
//! * `acc` — [`Mean`], the coverage-weighed mean.
//! * `sum` — a plain `Σ coverage.weigh(value)` over `Walk::for_each`.
//! * `sq`  — [`SquaredError`], which reads its table and corrects it by the
//!   coverage.
//!
//! The `shared` rows read the cache of the widest strip with a thinner thread:
//! what happens when several widths (one per color) share a single cache.
//!
//! Each walker is also driven through the squared-error criteria
//! ([`SquaredError`] and [`SquaredErrorAlpha`] with `α = 0.5`), whose search
//! loop sums a precomputed per-pixel buffer instead of the mean. `Clip` and
//! `Cached` must agree on those checksums too.
//!
//! Run with:
//!
//! ```sh
//! cargo bench -p string_art --bench walk
//!
//! # wasm, without the `image` dependency
//! cargo bench -p string_art --bench walk --target wasm32-wasip1 \
//!     --no-default-features --features clip,cached
//! ```
//!
//! The bench needs both built-in walkers.
//!
//! Environment:
//!
//! * `WALK_SIZES` — square resolutions (default `512,1024`).
//! * `WALK_CACHE` — resolutions that also bench the cache (default `512`).
//! * `WALK_CACHE_MIB` — cache budget per resolution (default `2048`).
//! * `WALK_NAILS` — nail count (default `512`).
//! * `WALK_MIN` — minimum nail distance (default `36`).
//! * `WALK_REPS` — timed repetitions per variant (default `5`).
//! * `WALK_STEPS` — steps used for the projection (default `3000`).
//! * `WALK_AA` — widths of the anti-aliased rows (default `0.5,1`; `0` turns
//!   them off).
//!
//! The cache of a strip is several times the size of the one of the line, so
//! at 512 nails it is skipped within the default budget. Try
//! `WALK_NAILS=256` to include it.

#[cfg(not(all(feature = "clip", feature = "cached")))]
compile_error!("the walk bench needs the `clip` and `cached` features");

use std::hint::black_box;
use std::time::Instant;

use string_art::Board;
use string_art::geometry::{Rect, Segment};
use string_art::nails::Circular;
use string_art::walk::Strip;
use string_art::{
    Criterion, Decay, Ellipse, Frac, Mean, Plane, Scalar, SquaredError, SquaredErrorAlpha,
    scalar_from_frac,
};
use string_art::{
    Walk,
    walk::{Cached, Clip},
};

type Seg = Segment<f32>;
type BenchBoard = Ellipse<Circular>;

fn env_list(name: &str, default: &str) -> Vec<u32> {
    std::env::var(name)
        .unwrap_or_else(|_| default.to_string())
        .split(',')
        .filter_map(|item| item.trim().parse().ok())
        .collect()
}

fn env_widths(name: &str, default: &str) -> Vec<f32> {
    std::env::var(name)
        .unwrap_or_else(|_| default.to_string())
        .split(',')
        .filter_map(|item| item.trim().parse::<f32>().ok())
        .filter(|width| *width > 0.0)
        .collect()
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

fn build_board(size: usize, nails: usize, min_distance: usize) -> BenchBoard {
    Ellipse::new(
        Rect::new(size as f32, size as f32),
        Circular(0.1),
        nails,
        min_distance,
    )
    .expect("invalid board")
}

/// Enumerates every segment through the public `Board` API.
fn segments_of(board: &BenchBoard) -> Vec<Seg> {
    board.segments().copied().collect()
}

/// The score of one candidate, folding its pixels as the computation does.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn score<W: Walk, C: Criterion, P: Plane>(
    walk: &W,
    rect: &Rect<usize>,
    criterion: &C,
    state: &C::State,
    key: usize,
    segment: &Seg,
    width: f32,
    plane: &P,
) -> C::Score {
    let mut acc = C::Acc::default();
    walk.for_each(rect, key, segment, width, |pixel, coverage| {
        criterion.add(state, &mut acc, plane, pixel, coverage);
    });
    criterion.finish(state, acc)
}

/// Deterministic weights, so every variant reads the same values.
fn weights(len: usize) -> Vec<Frac> {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        // `U0F32` is in `[0, 1)`: build the value from bits.
        out.push(Frac::from_bits(
            ((state >> 40) as u32 & 0xffff) * 0x0001_0001,
        ));
    }
    out
}

/// Reference: the same arithmetic as `Mean` over a `Clip`, written inline.
fn sum_ideal(segments: &[Seg], rect: &Rect<usize>, weights: &[Frac]) -> u64 {
    let mut check = 0u64;
    for segment in segments {
        let mut total = Scalar::ZERO;
        let mut count = 0u32;
        rect.for_each_pixel_index_in_segment(segment, |index| {
            total += Scalar::from_bits(u64::from(weights[index].to_bits()));
            count += 1;
        });
        if count > 0 {
            check = check.wrapping_add((total / Scalar::from_num(count)).to_bits());
        }
    }
    check
}

/// Drives a real walker over every segment, as the computation does.
fn sum_walk<W: Walk, P: Plane>(
    walk: &W,
    rect: &Rect<usize>,
    width: f32,
    segments: &[Seg],
    plane: &P,
) -> u64 {
    // The width comes from the layer at run time: do not let the compiler
    // see a constant.
    let width = black_box(width);
    let mut check = 0u64;
    for (key, segment) in segments.iter().enumerate() {
        check =
            check.wrapping_add(score(walk, rect, &Mean, &(), key, segment, width, plane).to_bits());
    }
    check
}

/// `Σ coverage.weigh(value)` and the pixel count over every segment.
fn plain_sum<W: Walk>(
    walk: &W,
    rect: &Rect<usize>,
    width: f32,
    segments: &[Seg],
    weights: &[Frac],
) -> u64 {
    let width = black_box(width);
    let mut check = 0u64;
    for (key, segment) in segments.iter().enumerate() {
        let mut total = Scalar::ZERO;
        let mut count = 0u32;
        walk.for_each(rect, key, segment, width, |index, coverage| {
            total += scalar_from_frac(coverage.weigh(weights[index]));
            count += 1;
        });
        check = check
            .wrapping_add(total.to_bits())
            .wrapping_add(u64::from(count));
    }
    check
}

/// Scores every segment through a criterion, as the computation does.
fn score_walk<W: Walk, C: Criterion, P: Plane>(
    walk: &W,
    rect: &Rect<usize>,
    width: f32,
    criterion: &C,
    segments: &[Seg],
    plane: &P,
    scores: &C::State,
) -> u64
where
    C::Score: Bits,
{
    let width = black_box(width);
    let mut check = 0u64;
    for (key, segment) in segments.iter().enumerate() {
        check = check
            .wrapping_add(score(walk, rect, criterion, scores, key, segment, width, plane).bits());
    }
    check
}

/// Checksum view of a criterion's score.
trait Bits {
    fn bits(self) -> u64;
}

impl Bits for Scalar {
    fn bits(self) -> u64 {
        self.to_bits()
    }
}

impl Bits for u64 {
    fn bits(self) -> u64 {
        self
    }
}

/// The cache as it was before the width and the raster existed: a flat list of
/// `u32` indices and the same loop, written inline. It is the reference that
/// `Cached<Line>` must match, run next to it in the same process so that both
/// share the memory layout and the clock.
struct LegacyCached {
    offsets: Vec<u32>,
    lengths: Vec<u32>,
    indices: Vec<u32>,
}

impl LegacyCached {
    fn new(segments: &[Seg], rect: &Rect<usize>) -> Self {
        let mut offsets = Vec::with_capacity(segments.len());
        let mut lengths = Vec::with_capacity(segments.len());
        let mut indices = Vec::new();
        for segment in segments {
            let start = indices.len();
            rect.for_each_pixel_index_in_segment(segment, |pixel| indices.push(pixel as u32));
            offsets.push(start as u32);
            lengths.push((indices.len() - start) as u32);
        }
        Self {
            offsets,
            lengths,
            indices,
        }
    }

    fn accumulate(&self, key: usize, weights: &[Frac]) -> Scalar {
        let start = self.offsets[key] as usize;
        let len = self.lengths[key] as usize;

        let mut total = Scalar::ZERO;
        for &pixel in &self.indices[start..start + len] {
            total += Scalar::from_bits(u64::from(weights[pixel as usize].to_bits()));
        }

        if len > 0 {
            total / Scalar::from_num(len as u32)
        } else {
            Scalar::ZERO
        }
    }

    fn sum_all(&self, segments: &[Seg], weights: &[Frac]) -> u64 {
        let mut check = 0u64;
        for key in 0..segments.len() {
            check = check.wrapping_add(self.accumulate(key, weights).to_bits());
        }
        check
    }
}

/// The cache of a strip as wide as `width`, or `None` (with a note) if it does
/// not fit the budget.
fn build_strip_cache(
    width: f32,
    board: &BenchBoard,
    rect: Rect<usize>,
    budget: usize,
) -> Option<(Cached<Strip>, f64)> {
    let strip = Strip::new(width);
    let estimate = Cached::estimate_with(&strip, board.segments());
    let start = Instant::now();
    match Cached::from_segments_with(strip, board.segments(), rect, budget) {
        Ok(cache) => {
            let build = start.elapsed().as_secs_f64();
            println!(
                "  strip cache w{width}: {:.1} MiB built in {:.1} ms",
                cache.bytes() as f64 / (1024.0 * 1024.0),
                build * 1000.0
            );
            Some((cache, build))
        }
        Err(error) => {
            println!(
                "  strip cache w{width}: skipped, needs {:.1} MiB (estimate {:.1} MiB), budget {:.1} MiB",
                error.needed as f64 / (1024.0 * 1024.0),
                estimate as f64 / (1024.0 * 1024.0),
                budget as f64 / (1024.0 * 1024.0),
            );
            None
        }
    }
}

fn count_pixels(segments: &[Seg], rect: &Rect<usize>) -> u64 {
    let mut count = 0u64;
    for segment in segments {
        rect.for_each_pixel_index_in_segment(segment, |_| count += 1);
    }
    count
}

struct Trial<'a> {
    name: String,
    body: Box<dyn FnMut() -> u64 + 'a>,
    /// One-off cost paid before the first pass, in seconds.
    startup: f64,
}

/// Runs every trial once per repetition, in round-robin order, so that frequency
/// drift hits all variants equally. Returns `(median, min)` in seconds.
fn run_trials(trials: &mut [Trial<'_>], reps: usize) -> Vec<(f64, f64)> {
    for _ in 0..2 {
        for trial in trials.iter_mut() {
            black_box((trial.body)());
        }
    }

    let mut samples = vec![Vec::with_capacity(reps); trials.len()];
    for _ in 0..reps {
        for (index, trial) in trials.iter_mut().enumerate() {
            let start = Instant::now();
            let value = (trial.body)();
            let elapsed = start.elapsed().as_secs_f64();
            black_box(value);
            samples[index].push(elapsed);
        }
    }

    samples
        .into_iter()
        .map(|mut samples| {
            samples.sort_by(f64::total_cmp);
            (samples[samples.len() / 2], samples[0])
        })
        .collect()
}

fn fmt_ms(seconds: f64) -> String {
    format!("{:>10.2}", seconds * 1000.0)
}

fn main() {
    let sizes = env_list("WALK_SIZES", "512,1024");
    let cache_sizes = env_list("WALK_CACHE", "512");
    let cache_budget = env_usize("WALK_CACHE_MIB", 2048) * 1024 * 1024;
    let nails = env_usize("WALK_NAILS", 512);
    let min_distance = env_usize("WALK_MIN", 36);
    let reps = env_usize("WALK_REPS", 5).max(1);
    let steps = env_usize("WALK_STEPS", 3000);
    let aa_widths = env_widths("WALK_AA", "0.5,1");

    println!(
        "walk microbenchmark | nails={nails} min_distance={min_distance} reps={reps} steps={steps}\n\
         (times in ms; min is the headline because the governor is `schedutil`)\n"
    );

    for size in sizes {
        let board = build_board(size as usize, nails, min_distance);
        let segments = segments_of(&board);
        let rect = Rect::new(size as usize, size as usize);
        let weights = weights(rect.area());
        let pixels = count_pixels(&segments, &rect);

        let expected = sum_ideal(&segments, &rect, &weights);

        let decay = Decay::Flat(Frac::from_num(0.2));
        let squared = SquaredError;
        let squared_scores = squared.init(rect, &weights, decay);
        let alpha = SquaredErrorAlpha::new(0.5);
        let alpha_scores = alpha.init(rect, &weights, decay);

        println!(
            "== {size}x{size} | {} segments | {} M valid pixels",
            segments.len(),
            pixels as f64 / 1e6
        );

        let clip = Clip::new();
        assert_eq!(
            expected,
            sum_walk(&clip, &rect, 1.0, &segments, &weights),
            "Clip does not match the reference at {size}x{size}"
        );
        let squared_expected = score_walk(
            &clip,
            &rect,
            1.0,
            &squared,
            &segments,
            &weights,
            &squared_scores,
        );
        let alpha_expected = score_walk(
            &clip,
            &rect,
            1.0,
            &alpha,
            &segments,
            &weights,
            &alpha_scores,
        );

        let cached = if cache_sizes.contains(&size) {
            let estimate = Cached::estimate(board.segments());
            let start = Instant::now();
            match Cached::from_segments(board.segments(), rect, cache_budget) {
                Ok(cache) => {
                    let build = start.elapsed().as_secs_f64();
                    assert_eq!(
                        expected,
                        sum_walk(&cache, &rect, 1.0, &segments, &weights),
                        "Cached does not match the reference at {size}x{size}"
                    );
                    assert_eq!(
                        squared_expected,
                        score_walk(
                            &cache,
                            &rect,
                            1.0,
                            &squared,
                            &segments,
                            &weights,
                            &squared_scores
                        ),
                        "Cached and Clip disagree on SquaredError at {size}x{size}"
                    );
                    assert_eq!(
                        alpha_expected,
                        score_walk(
                            &cache,
                            &rect,
                            1.0,
                            &alpha,
                            &segments,
                            &weights,
                            &alpha_scores
                        ),
                        "Cached and Clip disagree on SquaredErrorAlpha at {size}x{size}"
                    );
                    println!(
                        "  cache: {:.1} MiB built in {:.1} ms",
                        cache.bytes() as f64 / (1024.0 * 1024.0),
                        build * 1000.0
                    );
                    Some((cache, build))
                }
                Err(error) => {
                    println!(
                        "  cache: skipped, needs {:.1} MiB (estimate {:.1} MiB), budget {:.1} MiB",
                        error.needed as f64 / (1024.0 * 1024.0),
                        estimate as f64 / (1024.0 * 1024.0),
                        cache_budget as f64 / (1024.0 * 1024.0),
                    );
                    None
                }
            }
        } else {
            println!("  (cache skipped; add {size} to WALK_CACHE to include it)");
            None
        };

        // Anti-aliased walkers: one strip per width, as wide as the thread.
        let strip_caches = cache_sizes.contains(&size);
        let mut aa = Vec::new();
        for &width in &aa_widths {
            let clip = Clip::with_raster(Strip::new(width));
            let cache = if strip_caches {
                build_strip_cache(width, &board, rect, cache_budget)
            } else {
                None
            };
            if let Some((cache, _)) = &cache {
                assert_eq!(
                    sum_walk(&clip, &rect, width, &segments, &weights),
                    sum_walk(cache, &rect, width, &segments, &weights),
                    "Clip<Strip> and Cached<Strip> disagree on accumulate at width {width}"
                );
                assert_eq!(
                    plain_sum(&clip, &rect, width, &segments, &weights),
                    plain_sum(cache, &rect, width, &segments, &weights),
                    "Clip<Strip> and Cached<Strip> disagree on sum at width {width}"
                );
                assert_eq!(
                    score_walk(
                        &clip,
                        &rect,
                        width,
                        &squared,
                        &segments,
                        &weights,
                        &squared_scores
                    ),
                    score_walk(
                        cache,
                        &rect,
                        width,
                        &squared,
                        &segments,
                        &weights,
                        &squared_scores
                    ),
                    "Clip<Strip> and Cached<Strip> disagree on SquaredError at width {width}"
                );
            }
            aa.push((width, clip, cache));
        }
        // The widest cache, shared by the thinner threads.
        let shared = aa
            .iter()
            .filter(|(_, _, cache)| cache.is_some())
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(width, _, cache)| (*width, cache.as_ref().expect("filtered")));
        if let Some((max, cache)) = shared {
            for (width, _, own) in &aa {
                if *width < max
                    && let Some((own, _)) = own
                {
                    // The distance of a hit is quantized in steps of
                    // `reach / 255`, and the reach grows with the strip: a
                    // wider cache rounds a little coarser, so the sums are
                    // close, not equal.
                    let own = plain_sum(own, &rect, *width, &segments, &weights) as f64;
                    let wide = plain_sum(&cache.0, &rect, *width, &segments, &weights) as f64;
                    assert!(
                        (own - wide).abs() <= 1e-3 * own.abs(),
                        "a wider cache gives another sum at width {width}: {own} vs {wide}"
                    );
                }
            }
        }

        let legacy = cached
            .is_some()
            .then(|| LegacyCached::new(&segments, &rect));

        let mut trials = vec![
            Trial {
                name: "ideal".into(),
                body: Box::new(|| sum_ideal(&segments, &rect, &weights)),
                startup: 0.0,
            },
            Trial {
                name: "clip".into(),
                body: Box::new(|| sum_walk(&clip, &rect, 1.0, &segments, &weights)),
                startup: 0.0,
            },
            Trial {
                name: "clip sq".into(),
                body: Box::new(|| {
                    score_walk(
                        &clip,
                        &rect,
                        1.0,
                        &squared,
                        &segments,
                        &weights,
                        &squared_scores,
                    )
                }),
                startup: 0.0,
            },
            Trial {
                name: "clip sq α".into(),
                body: Box::new(|| {
                    score_walk(
                        &clip,
                        &rect,
                        1.0,
                        &alpha,
                        &segments,
                        &weights,
                        &alpha_scores,
                    )
                }),
                startup: 0.0,
            },
        ];
        if let Some(legacy) = &legacy {
            assert_eq!(
                expected,
                legacy.sum_all(&segments, &weights),
                "the legacy cache does not match the reference at {size}x{size}"
            );
            trials.push(Trial {
                name: "legacy cached".into(),
                body: Box::new(|| legacy.sum_all(&segments, &weights)),
                startup: 0.0,
            });
        }
        if let Some((cache, build)) = &cached {
            trials.push(Trial {
                name: "cached".into(),
                body: Box::new(|| sum_walk(cache, &rect, 1.0, &segments, &weights)),
                startup: *build,
            });
            trials.push(Trial {
                name: "cached sq".into(),
                body: Box::new(|| {
                    score_walk(
                        cache,
                        &rect,
                        1.0,
                        &squared,
                        &segments,
                        &weights,
                        &squared_scores,
                    )
                }),
                startup: *build,
            });
            trials.push(Trial {
                name: "cached sq α".into(),
                body: Box::new(|| {
                    score_walk(
                        cache,
                        &rect,
                        1.0,
                        &alpha,
                        &segments,
                        &weights,
                        &alpha_scores,
                    )
                }),
                startup: *build,
            });
        }

        {
            let (segments, weights) = (&segments, &weights);
            let (squared, squared_scores) = (&squared, &squared_scores);
            let rect = &rect;
            for (width, clip, cache) in &aa {
                let width = *width;
                trials.push(Trial {
                    name: format!("clip acc aa w{width}"),
                    body: Box::new(move || sum_walk(clip, rect, width, segments, weights)),
                    startup: 0.0,
                });
                trials.push(Trial {
                    name: format!("clip sq aa w{width}"),
                    body: Box::new(move || {
                        score_walk(
                            clip,
                            rect,
                            width,
                            squared,
                            segments,
                            weights,
                            squared_scores,
                        )
                    }),
                    startup: 0.0,
                });
                if let Some((cache, build)) = cache {
                    let build = *build;
                    trials.push(Trial {
                        name: format!("cached acc aa w{width}"),
                        body: Box::new(move || sum_walk(cache, rect, width, segments, weights)),
                        startup: build,
                    });
                    trials.push(Trial {
                        name: format!("cached sum aa w{width}"),
                        body: Box::new(move || plain_sum(cache, rect, width, segments, weights)),
                        startup: build,
                    });
                    trials.push(Trial {
                        name: format!("cached sq aa w{width}"),
                        body: Box::new(move || {
                            score_walk(
                                cache,
                                rect,
                                width,
                                squared,
                                segments,
                                weights,
                                squared_scores,
                            )
                        }),
                        startup: build,
                    });
                }
            }
            if let Some((max, (cache, build))) = shared {
                for (width, _, _) in &aa {
                    let width = *width;
                    if width >= max {
                        continue;
                    }
                    let build = *build;
                    trials.push(Trial {
                        name: format!("shared acc w{width}/{max}"),
                        body: Box::new(move || sum_walk(cache, rect, width, segments, weights)),
                        startup: build,
                    });
                    trials.push(Trial {
                        name: format!("shared sum w{width}/{max}"),
                        body: Box::new(move || plain_sum(cache, rect, width, segments, weights)),
                        startup: build,
                    });
                    trials.push(Trial {
                        name: format!("shared sq w{width}/{max}"),
                        body: Box::new(move || {
                            score_walk(
                                cache,
                                rect,
                                width,
                                squared,
                                segments,
                                weights,
                                squared_scores,
                            )
                        }),
                        startup: build,
                    });
                }
            }
        }

        let results = run_trials(&mut trials, reps);

        // Approximate how many full passes over the segment set a real run does:
        // every step evaluates `(nails - 2*min - 1) * links` candidates.
        let candidates_per_step = (nails.saturating_sub(2 * min_distance + 1)) * 2;
        let passes = (candidates_per_step * steps) as f64 / segments.len() as f64;

        println!(
            "  {:<22} {:>10} {:>10} {:>8} {:>10}",
            "variant", "median", "min", "ns/px", "proj. s"
        );
        for (trial, (median, min)) in trials.iter().zip(&results) {
            println!(
                "  {:<22} {} {} {:>8.2} {:>9.2}",
                trial.name,
                fmt_ms(*median),
                fmt_ms(*min),
                min * 1e9 / pixels as f64,
                min * passes + trial.startup
            );
        }

        let baseline = results[0].1;
        let line = trials
            .iter()
            .zip(&results)
            .skip(1)
            .map(|(trial, (_, min))| format!("{} {:.2}x", trial.name, baseline / min))
            .collect::<Vec<_>>()
            .join(" | ");
        println!("  speedup vs ideal: {line}");
        println!("  projection: {passes:.1} passes over the segment set for {steps} steps");
        println!();
    }
}
