//! Runs a multicolor computation with rings on a synthetic image and writes
//! the threads to a PNG, printing how the threads were split. The threads are
//! painted with the first ones on top, as they lie on the board.
//!
//! ```sh
//! cargo run --release -p string_art --features multicolor,serial --example multicolor_rings -- [RINGS] [WIDTH] [OUT]
//! ```

use std::time::Instant;

use string_art::color::Image;
use string_art::geometry::Rect;
use string_art::nails;
use string_art::*;
use string_art_multicolor::MulticolorPipeline;
use string_art_multicolor::space::{LinearRgb, OkLab};
use string_art_multicolor::weighting::Dithered;

const SIZE: u32 = 300;
const NAILS: usize = 200;
const MIN_DISTANCE: usize = 10;
const THREADS: u32 = 2500;

/// Red disc at the center, black ring around it, white elsewhere.
fn test_image() -> image::RgbImage {
    let c = SIZE as f32 / 2.;
    image::RgbImage::from_fn(SIZE, SIZE, |x, y| {
        let r = (x as f32 + 0.5 - c).hypot(y as f32 + 0.5 - c) / c;
        match r {
            r if r < 0.3 => image::Rgb([200, 30, 30]),
            r if r < 0.6 => image::Rgb([20, 20, 20]),
            _ => image::Rgb([240, 240, 240]),
        }
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rings: u8 = args.first().map_or(5, |a| a.parse().expect("RINGS"));
    let width: f32 = args.get(1).map_or(1., |a| a.parse().expect("WIDTH"));
    let out = args.get(2).map_or("multicolor_rings.png", String::as_str);

    let image: Image = test_image().into();
    let palette = vec![
        Thread::new([0.8f32, 0.1, 0.1], 0.8, width),
        Thread::new([0.05, 0.05, 0.05], 0.9, width),
        Thread::new([0.95, 0.95, 0.95], 0.9, width),
    ];
    let multicolor = MulticolorPipeline::from_image(
        &image,
        palette.clone(),
        nails::Anchor::default(),
        THREADS,
        OkLab,
        LinearRgb,
        Dithered,
        RingOptions { count: rings },
    )
    .expect("palette");

    let board = Ellipse::new(
        Rect::new(SIZE as f32, SIZE as f32),
        nails::Circular(0.1),
        NAILS,
        MIN_DISTANCE,
    )
    .expect("invalid board");
    let rect = Rect::new(SIZE as usize, SIZE as usize);

    let start = Instant::now();
    let mut computation = Computation::new(
        SerialExec,
        multicolor,
        board,
        rect,
        Decay::Percentage(Frac::from_num(0.5)),
        Mean,
        |_| Ok::<_, std::convert::Infallible>(Clip::new(rect)),
    )
    .expect("the color maps do not match the area");
    let prepared = start.elapsed();

    let pipeline = computation.pipeline();
    println!("rings: {rings}, width: {width}, prepared in {prepared:?}");
    println!("pixels per color: {:?}", pipeline.counts());
    println!("threads per color: {:?}", pipeline.quotas());
    println!("coverage: {:.3}", pipeline.coverage());
    for (color, row) in pipeline.phase_quotas().iter().enumerate() {
        println!("  color {color}, threads per phase (outer first): {row:?}");
    }

    let steps: Vec<_> = computation
        .by_ref()
        .map(|step| step.expect("failed step"))
        .collect();
    println!("{} threads in {:?}", steps.len(), start.elapsed());

    // The first threads end on top: paint from the last one.
    let mut canvas = vec![[1f32; 3]; (SIZE * SIZE) as usize];
    for step in steps.iter().rev() {
        let thread = palette[usize::from(step.color)];
        rect.for_each_pixel_index_in_segment(&step.segment, |i| {
            for (c, &t) in canvas[i].iter_mut().zip(&thread.color) {
                *c += (t - *c) * thread.opacity * 0.6;
            }
        });
    }

    let img = image::RgbImage::from_fn(SIZE, SIZE, |x, y| {
        let p = canvas[(y * SIZE + x) as usize];
        image::Rgb(p.map(|v| (v.clamp(0., 1.) * 255.) as u8))
    });
    img.save(out).expect("write png");
    println!("written {out}");
}
