use derive_more::*;
use string_art_grid::Grid;

/// The pixels of an image, row-major, in any [`Color`](crate::Color) type.
///
/// Images of 8 bits per channel are kept as they are, `[u8; 3]`: whoever needs
/// floats converts on read.
#[derive(Clone, Debug, Deref, DerefMut, From)]
pub struct Image<C = (f32, f32, f32)>(pub Grid<C>);

#[cfg(feature = "image")]
mod from_image {
    use super::*;
    use image::*;
    use string_art_geometry::Rect;

    impl From<DynamicImage> for Image<[u8; 3]> {
        fn from(value: DynamicImage) -> Self {
            Self(unsafe {
                Grid::from_raw(
                    value
                        .pixels()
                        .map(|(_, _, pixel)| {
                            let [r, g, b, _] = pixel.0;
                            [r, g, b]
                        })
                        .collect(),
                    Rect::new(value.height() as usize, value.width() as usize),
                )
            })
        }
    }

    impl From<RgbImage> for Image<[u8; 3]> {
        fn from(value: RgbImage) -> Self {
            Self(unsafe {
                Grid::from_raw(
                    value.pixels().map(|pixel| pixel.0).collect(),
                    Rect::new(value.height() as usize, value.width() as usize),
                )
            })
        }
    }

    impl From<RgbaImage> for Image<[u8; 3]> {
        fn from(value: RgbaImage) -> Self {
            Self(unsafe {
                Grid::from_raw(
                    value
                        .pixels()
                        .map(|pixel| {
                            let [r, g, b, _] = pixel.0;
                            [r, g, b]
                        })
                        .collect(),
                    Rect::new(value.height() as usize, value.width() as usize),
                )
            })
        }
    }

    impl From<Rgb32FImage> for Image {
        fn from(value: Rgb32FImage) -> Self {
            Self(unsafe {
                Grid::from_raw(
                    value.pixels().map(|pixel| pixel.0.into()).collect(),
                    Rect::new(value.height() as usize, value.width() as usize),
                )
            })
        }
    }

    impl From<Rgba32FImage> for Image {
        fn from(value: Rgba32FImage) -> Self {
            Self(unsafe {
                Grid::from_raw(
                    value
                        .pixels()
                        .map(|pixel| {
                            let [r, g, b, _] = pixel.0;
                            (r, g, b)
                        })
                        .collect(),
                    Rect::new(value.height() as usize, value.width() as usize),
                )
            })
        }
    }
}
