//! The board as one more color, that costs no threads.

use string_art_color::{Channel, Color, Image};
use string_art_grid::Grid;

use crate::space::srgb_of;

/// `image` laid over a board of color `background`, or `None` if it is opaque
/// and hides the board whole.
///
/// The blend is done in sRGB, as image viewers do.
pub(crate) fn lay_over<I: Color, C: Color>(
    image: &Image<I>,
    background: &C,
) -> Option<Image<[f32; 3]>> {
    let alpha = |pixel: &I| pixel.a().to_unit();
    if image.buffer().iter().all(|pixel| alpha(pixel) >= 1.) {
        return None;
    }
    let board = srgb_of(background);
    let pixels = image
        .buffer()
        .iter()
        .map(|pixel| {
            let alpha = alpha(pixel);
            (srgb_of(pixel) * alpha + board * (1. - alpha)).0
        })
        .collect();
    // SAFETY: one pixel for each one of `image`, in the same order.
    Some(Image(unsafe { Grid::from_raw(pixels, *image.rect()) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use string_art_geometry::Rect;

    fn image<C>(pixels: Vec<C>) -> Image<C> {
        let rect = Rect::new(1, pixels.len());
        Image(unsafe { Grid::from_raw(pixels.into_boxed_slice(), rect) })
    }

    #[test]
    fn transparent_pixels_show_the_board() {
        let source = image(vec![[0., 0., 0., 0.], [0., 0., 0., 0.5], [0., 0., 0., 1.]]);
        let out = lay_over(&source, &[1f32, 0.5, 0.]).unwrap();
        assert_eq!(out.buffer()[..], [[1., 0.5, 0.], [0.5, 0.25, 0.], [0.; 3]]);
    }

    #[test]
    fn opaque_images_are_left_alone() {
        assert!(lay_over(&image(vec![[0u8, 0, 0, 255]; 4]), &[1f32; 3]).is_none());
        assert!(lay_over(&image(vec![[0.5f32; 3]; 4]), &[1f32; 3]).is_none());
    }
}
