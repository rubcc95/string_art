//! Picks the colors of the palette that suit the image.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver},
};

use image::RgbaImage;
use string_art::color::Image;
use string_art::{SelectOptions, select_palette};

use crate::guard;
use crate::pool::Pool;
use crate::settings::{COLORS, DitherSpace, MAX_THREADS, Multi};

use super::ellipse::EllipseFrame;
use super::prepare::{Content, ImageKey, Pixels, prepare_image};

/// Pixels of the image the search works on. It reduces them further.
const PIXELS: usize = 192 * 192;

/// A search running in the background.
pub struct Search {
    colors: Receiver<Vec<[u8; 3]>>,
    /// Raised if its thread died: it will never report back.
    crashed: Arc<AtomicBool>,
}

impl Search {
    /// Searches the colors for the part of `rgba` in `frame`, among the usual
    /// ones and the ones `multi` already has.
    pub fn start(pool: &Pool, rgba: Arc<RgbaImage>, frame: EllipseFrame, multi: &Multi) -> Self {
        // The ones of the user first: they win the ties.
        let mut candidates: Vec<[u8; 3]> = multi.threads().iter().map(|t| t.color).collect();
        for color in COLORS {
            if !candidates.contains(&color) {
                candidates.push(color);
            }
        }
        let (board, space) = (multi.board, multi.dither_space);
        let (sender, colors) = mpsc::channel();
        let crashed = Arc::new(AtomicBool::new(false));
        let search = Self {
            colors,
            crashed: crashed.clone(),
        };
        pool.spawn(move || {
            let on_panic = || crashed.store(true, Ordering::Release);
            let _ = guard::guarded(on_panic, || {
                let _ = sender.send(suggest(&rgba, frame, board, space, &candidates));
            });
        });
        search
    }

    /// The colors, once: empty if there is nothing to suggest. `None` while it
    /// is still searching.
    pub fn poll(&self) -> Option<Vec<[u8; 3]>> {
        match self.colors.try_recv() {
            Ok(colors) => Some(colors),
            Err(_) => self.crashed.load(Ordering::Acquire).then(Vec::new),
        }
    }
}

fn suggest(
    rgba: &RgbaImage,
    frame: EllipseFrame,
    board: [u8; 3],
    space: DitherSpace,
    candidates: &[[u8; 3]],
) -> Vec<[u8; 3]> {
    let key = ImageKey {
        frame,
        pixels: PIXELS,
        content: Content::Colors { board },
    };
    let Ok(prepared) = prepare_image(rgba, key) else {
        return Vec::new();
    };
    let Pixels::Colors(mut image) = prepared.pixels else {
        return Vec::new();
    };
    leave_corners(&mut image, board);
    let options = SelectOptions {
        max_colors: MAX_THREADS,
        ..Default::default()
    };
    select_palette(&image, candidates, Some(&board), &space, &options)
        .unwrap_or_default()
        .into_iter()
        .map(|index| candidates[index])
        .collect()
}

/// Paints what falls out of the ellipse with the color of the board, so that it
/// asks for no thread.
fn leave_corners(image: &mut Image<[u8; 3]>, board: [u8; 3]) {
    let width = image.rect().width;
    let (rx, ry) = (width as f32 / 2., image.rect().height as f32 / 2.);
    for (index, pixel) in image.buffer_mut().iter_mut().enumerate() {
        let x = ((index % width) as f32 + 0.5 - rx) / rx;
        let y = ((index / width) as f32 + 0.5 - ry) / ry;
        if x * x + y * y > 1. {
            *pixel = board;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 3] = COLORS[2];
    const BLUE: [u8; 3] = COLORS[4];

    /// Red, with the corners blue and the center transparent.
    #[test]
    fn only_what_the_threads_draw_counts() {
        let image = RgbaImage::from_fn(200, 200, |x, y| {
            let (x, y) = (x as f32 / 100. - 1., y as f32 / 100. - 1.);
            let r = x.hypot(y);
            let [red, green, blue] = if r > 1. { BLUE } else { RED };
            image::Rgba([red, green, blue, if r < 0.3 { 0 } else { 255 }])
        });
        let colors = suggest(
            &image,
            EllipseFrame::FULL,
            [255; 3],
            DitherSpace::Srgb,
            &COLORS,
        );
        assert_eq!(colors, [RED]);
    }

    #[test]
    fn an_image_like_the_board_needs_no_colors() {
        let image = RgbaImage::from_pixel(64, 64, image::Rgba([255; 4]));
        assert!(
            suggest(
                &image,
                EllipseFrame::FULL,
                [255; 3],
                DitherSpace::Srgb,
                &COLORS
            )
            .is_empty()
        );
    }
}
