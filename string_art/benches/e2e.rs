//! End-to-end benchmark: the whole search loop through `Computation`.
//!
//! It only uses the public surface that is stable across the refactors
//! (`Computation::new`, `Clip`, `Cached`, the criteria), so the same file runs
//! against any commit. Each row prints the time per step and a checksum of the
//! chosen segments; two commits must print the same checksums.
//!
//! ```sh
//! cargo bench -p string_art --bench e2e
//! ```
//!
//! Environment: `E2E_SIZE` (default 512), `E2E_NAILS` (512), `E2E_MIN` (36),
//! `E2E_STEPS` (600), `E2E_REPS` (5),
//! `E2E_ONLY` (substring of the row label).

use std::time::Instant;

use string_art::computation::ComputationExecutor;
use string_art::geometry::Rect;
use string_art::nails::Circular;
use string_art::walk::{Cached, Clip};
use string_art::{
    Board, Computation, Criterion, Decay, Ellipse, Frac, Mean, Monochrome, Pool, SerialExec,
    SquaredError, SquaredErrorAlpha, Walk,
};
use string_art_rayon::RayonExec;

type BenchBoard = Ellipse<Circular>;

fn env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// Deterministic image-like weights: a smooth gradient plus noise.
fn weights(size: usize) -> Vec<Frac> {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    (0..size * size)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let (x, y) = ((i % size) as u64, (i / size) as u64);
            let g = ((x * 3 + y * 5) % (size as u64 * 2)) as u32 * (u32::MAX / (size as u32 * 2));
            let noise = (state >> 48) as u32 * 0x1_0001 / 4;
            Frac::from_bits(g / 2 + noise)
        })
        .collect()
}

fn run<X, C, W>(
    exec: X,
    criterion: C,
    make_walk: impl FnOnce(&BenchBoard, Rect<usize>) -> W,
    size: usize,
    nails: usize,
    min: usize,
    steps: u32,
) -> (f64, f64, u64)
where
    X: ComputationExecutor<BenchBoard, W, C>,
    C: Criterion,
    W: Walk,
{
    let ellipse = Ellipse::new(
        Rect::new(size as f32, size as f32),
        Circular(0.1),
        nails,
        min,
    )
    .expect("board");
    let rect = Rect::new(size, size);
    let schedule = Monochrome::new(rect, weights(size), steps);
    let setup = Instant::now();
    let walk = make_walk(&ellipse, rect);
    let computation = Computation::new(
        exec,
        ellipse,
        walk,
        criterion,
        schedule,
        Decay::Flat(Frac::from_num(0.2)),
    );
    let setup = setup.elapsed().as_secs_f64();

    let start = Instant::now();
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut n = 0u32;
    for step in computation {
        let step = step.expect("step");
        for v in [
            step.segment.start.x,
            step.segment.start.y,
            step.segment.end.x,
        ] {
            hash = (hash ^ u64::from(v.to_bits())).wrapping_mul(0x100_0000_01b3);
        }
        n += 1;
    }
    let per_step = start.elapsed().as_secs_f64() * 1e3 / f64::from(n.max(1));
    (per_step, setup, hash)
}

fn best<F: FnMut() -> (f64, f64, u64)>(reps: usize, mut f: F) -> (f64, f64, u64) {
    let mut best = (f64::MAX, 0.0, 0);
    for _ in 0..reps {
        let r = f();
        if r.0 < best.0 {
            best = r;
        }
    }
    best
}

fn main() {
    let size = env("E2E_SIZE", 512);
    let nails = env("E2E_NAILS", 512);
    let min = env("E2E_MIN", 36);
    let steps = env("E2E_STEPS", 600) as u32;
    let reps = env("E2E_REPS", 5);
    println!("size {size}, nails {nails}, min {min}, steps {steps}, best of {reps}");
    println!(
        "{:<34} {:>11} {:>10}  checksum",
        "row", "ms/step", "setup ms"
    );

    let only = std::env::var("E2E_ONLY").unwrap_or_default();
    macro_rules! row {
        ($label:expr, $exec:expr, $crit:expr, $walk:expr) => {{
            if $label.contains(only.as_str()) {
                let (ms, setup, hash) =
                    best(reps, || run($exec, $crit, $walk, size, nails, min, steps));
                println!(
                    "{:<34} {:>11.4} {:>10.1}  {hash:016x}",
                    $label,
                    ms,
                    setup * 1e3
                );
            }
        }};
    }

    let clip = |_: &BenchBoard, _rect| Clip::new();
    let cached = |b: &BenchBoard, rect| {
        Cached::from_segments(b.segments(), rect, usize::MAX).expect("cache")
    };

    row!("serial  clip   mean", SerialExec, Mean, clip);
    row!("serial  clip   sq", SerialExec, SquaredError, clip);
    row!(
        "serial  clip   sq-alpha.5",
        SerialExec,
        SquaredErrorAlpha::new(0.5),
        clip
    );
    row!("serial  cached mean", SerialExec, Mean, cached);
    row!("serial  cached sq", SerialExec, SquaredError, cached);
    row!(
        "serial  cached sq-alpha.5",
        SerialExec,
        SquaredErrorAlpha::new(0.5),
        cached
    );

    // The threads of a `Pool` live as long as the process: one for every row.
    let pool = Pool::new();
    row!("pool    clip   mean", pool.executor(), Mean, clip);
    row!("pool    clip   sq", pool.executor(), SquaredError, clip);
    row!("pool    cached mean", pool.executor(), Mean, cached);
    row!("pool    cached sq", pool.executor(), SquaredError, cached);
    let rayon = RayonExec::auto();
    row!("rayon   clip   mean", rayon.clone(), Mean, clip);
    row!("rayon   clip   sq", rayon.clone(), SquaredError, clip);
    row!("rayon   cached mean", rayon.clone(), Mean, cached);
    row!("rayon   cached sq", rayon.clone(), SquaredError, cached);
}
