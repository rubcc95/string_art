//! The live preview of one computation.

use crate::raster::{Canvas, Rgb};
use crate::settings::{Settings, ThreadSettings};

use super::run::Run;

fn unit(color: [u8; 3]) -> Rgb {
    color.map(|channel| f32::from(channel) / 255.)
}

/// How the lines of one color are painted.
#[derive(Clone, Copy)]
struct Paint {
    color: Rgb,
    /// Width, in computation pixels.
    thickness: f32,
    /// How much of what is under it the thread hides.
    opacity: f32,
}

/// Straight RGBA pixels, transparent outside the board.
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub struct Preview {
    /// Released once every line is drawn and none can come.
    canvas: Option<Canvas>,
    /// One per color, as [`Line::color`](super::run::Line::color) counts them.
    paints: Vec<Paint>,
    /// Colour of the board under the threads.
    board: Rgb,
    /// Lines already drawn into the canvas.
    drawn: usize,
    /// Latest image of the canvas, until the window takes it.
    image: Option<PreviewImage>,
    /// Whether any image was made: the first one shows the empty board.
    started: bool,
}

impl Preview {
    /// The preview of a computation of `width` × `height` pixels started with
    /// `settings`.
    pub(super) fn new(canvas: Canvas, settings: &Settings, width: usize, height: usize) -> Self {
        let paint = |thread: &ThreadSettings| Paint {
            color: unit(thread.color),
            thickness: settings.thread_width_px(thread.style, width, height),
            opacity: thread.style.opacity,
        };
        Self {
            canvas: Some(canvas),
            paints: settings.palette().iter().map(paint).collect(),
            board: unit(settings.board()),
            drawn: 0,
            image: None,
            started: false,
        }
    }

    /// The latest image, once: the window keeps the pixels from then on.
    pub(super) fn take_image(&mut self) -> Option<PreviewImage> {
        self.image.take()
    }

    #[cfg(test)]
    pub(super) fn has_image(&self) -> bool {
        self.image.is_some()
    }

    /// Whether more lines can come.
    pub(super) fn is_live(&self) -> bool {
        self.canvas.is_some()
    }

    /// Draws the lines published since the last call and builds a new image.
    /// Returns whether the image changed.
    pub(super) fn update(&mut self, run: &mut Run) -> bool {
        let Some(canvas) = &mut self.canvas else {
            return false;
        };
        if self.started && run.published() <= self.drawn {
            return false;
        }

        let (drawn, paints) = (self.drawn, &self.paints);
        self.drawn = run.with_lines(|lines| {
            for line in lines.get(drawn..).unwrap_or_default() {
                let paint = paints[usize::from(line.color)];
                canvas.draw_under(&line.segment, paint.color, paint.thickness, paint.opacity);
            }
            lines.len().max(drawn)
        });
        // Out of memory for the image: keep showing the previous one and try
        // again on the next tick.
        let Some(pixels) = canvas.to_rgba(self.board) else {
            return false;
        };
        let (width, height) = canvas.dimensions();
        self.image = Some(PreviewImage {
            width,
            height,
            pixels,
        });
        self.started = true;
        true
    }

    /// Frees the canvas when the `published` lines are drawn and no more can
    /// come.
    pub(super) fn release_if_complete(&mut self, published: usize) {
        if self.started && self.drawn >= published {
            self.canvas = None;
        }
    }
}
