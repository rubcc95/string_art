//! Compares the serial backend with the standard-thread backend.
//!
//! Both must produce exactly the same steps; if the work distribution changes,
//! the example exits with an error. It also prints how long each run takes, so
//! it doubles as a quick smoke test for the parallel pool.
//!
//! ```sh
//! cargo run --release -p string_art --example parallel_check
//! ```

use std::time::Instant;

use string_art::computation::ComputationExecutor;
use string_art::geometry::Rect;
use string_art::nails;
use string_art::*;
use string_art::{SerialExec, ThreadsExec};

const SIZE: u32 = 256;
const NAILS: usize = 64;
const MIN_DISTANCE: usize = 8;
const STEPS: u32 = 500;

type BenchBoard = Ellipse<nails::Circular>;

fn test_image(size: u32) -> image::RgbImage {
    let center = size as f32 / 2.0;
    image::RgbImage::from_fn(size, size, |x, y| {
        let dx = x as f32 - center;
        let dy = y as f32 - center;
        let v = (dx.hypot(dy) / center * 255.0).min(255.0) as u8;
        image::Rgb([v, v, v])
    })
}

/// Runs `steps` steps and returns the trace, so both backends can be compared.
fn run<X>(par: X) -> Vec<(usize, u8, f32, f32)>
where
    X: ComputationExecutor<BenchBoard, Clip, Mean>,
{
    let image = test_image(SIZE);
    let layers = Monochrome::layers_from_image(&image);
    let board = Ellipse::new(
        Rect::new(SIZE as f32, SIZE as f32),
        nails::Circular(0.1),
        NAILS,
        MIN_DISTANCE,
    )
    .expect("invalid board");
    let rect = Rect::new(SIZE as usize, SIZE as usize);

    let computation = Computation::new(
        par,
        board,
        Clip::new(rect),
        Mean,
        layers,
        Monochrome::new(STEPS),
        Decay::Flat(Frac::from_num(0.2)),
    );

    computation
        .map(|step| {
            let step = step.expect("failed step");
            (
                step.anchor.nail,
                step.anchor.link.0,
                step.segment.start.x,
                step.segment.start.y,
            )
        })
        .collect()
}

fn main() {
    let start = Instant::now();
    let serial = run(SerialExec);
    let serial_ms = start.elapsed().as_secs_f64() * 1000.0;

    let par = ThreadsExec::auto();
    let workers = par.threads();
    let start = Instant::now();
    let parallel = run(par);
    let parallel_ms = start.elapsed().as_secs_f64() * 1000.0;

    println!(
        "serial: {:>8.1} ms  ({} steps, 1 thread)",
        serial_ms,
        serial.len()
    );
    println!(
        "threads:{:>8.1} ms  ({} steps, {workers} threads)",
        parallel_ms,
        parallel.len()
    );

    if serial == parallel {
        println!("OK: same result step by step.");
    } else {
        let first = serial
            .iter()
            .zip(&parallel)
            .position(|(a, b)| a != b)
            .unwrap_or(0);
        eprintln!(
            "DIFFERENT at step {first}: {:?} != {:?}",
            serial.get(first),
            parallel.get(first)
        );
        std::process::exit(1);
    }
}
