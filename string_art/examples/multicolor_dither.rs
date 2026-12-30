//! Only dithers `assets/lion.png` over the palette and writes the result to
//! `multicolor_dither.png`, to see which color the dithering gives each pixel.
//!
//! ```sh
//! cargo run --release -p string_art --features multicolor --example multicolor_dither
//! ```

use string_art::color::Image;
use string_art_multicolor::dither::dither;
use string_art_multicolor::space::Srgb;

const SIZE: u32 = 600;

fn main() {
    let source = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/assets/lion.png"
    ))
    .expect("cannot open lion.png")
    .resize_to_fill(SIZE, SIZE, image::imageops::FilterType::Lanczos3)
    .to_rgb8();

    let palette = [
        [1., 0., 0.],          // red
        [1., 140. / 255., 0.], // orange
        [1., 1., 1.],          // white
        [0., 0., 0.],          // black
    ];

    // `OkLab` instead of `Srgb` gives a slightly more vivid result.
    let output = dither(&Image::from(source.clone()), &palette, &Srgb).expect("invalid palette");
    println!("pixels per color: {:?}", output.counts);

    let indices = output.ditherer.indices();
    image::RgbImage::from_fn(SIZE, SIZE, |x, y| {
        let color = palette[usize::from(indices[(y * SIZE + x) as usize])];
        image::Rgb(color.map(|v: f32| (v * 255.) as u8))
    })
    .save("multicolor_dither.png")
    .expect("cannot write the output");

    // The resized source, to compare with.
    source
        .save("multicolor_dither_source.png")
        .expect("cannot write the source");
}
