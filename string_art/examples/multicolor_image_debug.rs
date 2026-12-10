//! Debug version of `multicolor_image`: prints how the threads are split.
//!
//! Draws `assets/lion.png` in multicolor on an ellipse board, using a palette
//! of red, orange, white and black threads, and writes the result to
//! `multicolor_rings_debug.svg`.
//!
//! ```sh
//! cargo run --release -p string_art --features multicolor,serial --example multicolor_rings_debug
//! ```

use string_art::color::Image;
use string_art::geometry::{Rect, Segment};
use string_art::nails;
use string_art::*;
use string_art_multicolor::MulticolorPipeline;
use string_art_multicolor::space::{LinearRgb, OkLab};
use string_art_multicolor::weighting::Dithered;

const SIZE: u32 = 600;
const NAILS: usize = 512;
const MIN_DISTANCE: usize = 20;
const THREADS: u32 = 8000;
/// Thread width, in pixels of the board.
/// Number of rings.
const RINGS: u8 = 3;
const WIDTH: f32 = 0.4;

fn main() {
    // The source image, resized to the board.
    let source = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/assets/lion.png"
    ))
    .expect("cannot open lion.png")
    .resize_to_fill(SIZE, SIZE, image::imageops::FilterType::Lanczos3)
    .to_rgb8();

    // Thread::new(color, opacity, width)
    let palette = vec![
        Thread::new([1., 0., 0.], 0.8, WIDTH),          // red
        Thread::new([1., 140. / 255., 0.], 0.8, WIDTH), // orange
        Thread::new([1., 1., 1.], 0.9, WIDTH),          // white
        Thread::new([0., 0., 0.], 0.9, WIDTH),          // black
    ];

    let pipeline = MulticolorPipeline::from_image(
        &Image::from(source),
        palette.clone(),
        nails::Anchor::default(),
        THREADS,
        OkLab,
        LinearRgb,
        Dithered,
        RingOptions { count: RINGS },
    )
    .expect("invalid palette");

    let board = Ellipse::new(
        Rect::new(SIZE as f32, SIZE as f32),
        nails::Circular(0.1),
        NAILS,
        MIN_DISTANCE,
    )
    .expect("invalid board");
    let rect = Rect::new(SIZE as usize, SIZE as usize);

    let computation = Computation::new(
        SerialExec,
        pipeline,
        board,
        rect,
        Decay::Percentage(Frac::from_num(0.1)),
        Mean,
        |_| Ok::<_, std::convert::Infallible>(Clip::new(rect)),
    )
    .expect("the color maps do not match the area");

    let p = computation.pipeline();
    println!("rings: {RINGS}, threads: {THREADS}");
    println!("pixels per color: {:?}", p.counts());
    println!("threads per color: {:?}", p.quotas());
    println!("coverage: {:.3}", p.coverage());
    for (c, r) in p.ring_counts().iter().enumerate() {
        println!("color {c} pixels per ring (outer first): {r:?}");
    }
    for (c, r) in p.phase_quotas().iter().enumerate() {
        println!("color {c} threads per phase (outer first): {r:?}");
    }

    // One SVG line per thread. The first threads end on top, so they are
    // drawn last.
    let steps: Vec<_> = computation.map(|step| step.expect("failed step")).collect();
    let mut svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {SIZE} {SIZE}'>\n\
         <rect width='100%' height='100%' fill='white'/>\n"
    );
    for step in steps.iter().rev() {
        let thread = palette[usize::from(step.color)];
        let [r, g, b] = thread.color.map(|v| (v * 255.) as u8);
        let Segment { start, end } = step.segment;
        svg += &format!(
            "<line x1='{}' y1='{}' x2='{}' y2='{}' stroke='rgb({r},{g},{b})' \
             stroke-opacity='{}' stroke-width='{WIDTH}'/>\n",
            start.x, start.y, end.x, end.y, thread.opacity
        );
    }
    svg += "</svg>\n";

    std::fs::write("multicolor_rings_debug.svg", svg).expect("cannot write the output");
    println!(
        "{} threads written to multicolor_rings_debug.svg",
        steps.len()
    );
}
