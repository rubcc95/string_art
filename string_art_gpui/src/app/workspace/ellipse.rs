//! Ellipse state for one workspace: frame, hover, arrows and drag.

use gpui::{Bounds, Pixels, Point};

use crate::app::settings::Axis;
use crate::ui::{EllipseDragKind, EllipseFrame, EllipsePointerEvent, ResizeHandle};

/// Smallest ellipse size, as a fraction of the image.
const MIN_SIZE: f32 = 0.03;

/// Everything the overlay needs to know about this workspace's ellipse.
pub(crate) struct EllipseState {
    pub frame: EllipseFrame,
    pub hover: Option<ResizeHandle>,
    pub arrows_seen: [bool; 8],
    drag: Option<EllipseDrag>,
}

impl Default for EllipseState {
    fn default() -> Self {
        Self {
            frame: EllipseFrame::FULL,
            hover: None,
            arrows_seen: [false; 8],
            drag: None,
        }
    }
}

impl EllipseState {
    /// Whether the pointer is moving or resizing the ellipse.
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Applies a pointer event. Returns `true` when the view should repaint.
    pub fn pointer(&mut self, event: &EllipsePointerEvent) -> bool {
        match *event {
            EllipsePointerEvent::Down { kind, position } => {
                self.drag = Some(EllipseDrag::new(kind, position, self.frame));
                let hover = match kind {
                    EllipseDragKind::Resize(handle) => {
                        self.arrows_seen[handle.index()] = true;
                        Some(handle)
                    }
                    EllipseDragKind::Move => None,
                };
                let changed = self.hover != hover;
                self.hover = hover;
                changed
            }
            EllipsePointerEvent::Move {
                position,
                image_bounds,
            } => {
                let Some(drag) = self.drag else {
                    return false;
                };
                let frame = drag.update(position, image_bounds);
                let changed = frame != self.frame;
                self.frame = frame;
                changed
            }
            EllipsePointerEvent::Hover(hover) => {
                self.drag = None;
                if let Some(handle) = hover {
                    self.arrows_seen[handle.index()] = true;
                }
                let changed = self.hover != hover;
                self.hover = hover;
                changed
            }
            EllipsePointerEvent::Up => {
                self.drag = None;
                false
            }
        }
    }
}

/// Height divided by width of `frame`, in pixels of an image of
/// `image_width × image_height`.
pub(crate) fn pixel_aspect(frame: EllipseFrame, image_width: u32, image_height: u32) -> f64 {
    (f64::from(frame.height) * f64::from(image_height))
        / (f64::from(frame.width) * f64::from(image_width))
}

/// Reshapes `frame` to `aspect` (height / width, in image pixels) by changing
/// the dimension along `axis` and keeping the other one.
///
/// The ellipse keeps its centre and moves only as needed to stay inside the
/// image. When the dimension along `axis` cannot reach the size the aspect
/// asks for (it would leave the image or fall under the minimum size), it
/// stays at the limit and the other dimension changes instead. If neither
/// fits, the result is the closest aspect possible: the caller compares it
/// with [`pixel_aspect`].
pub(crate) fn fit_aspect(
    frame: EllipseFrame,
    aspect: f64,
    axis: Axis,
    image_width: u32,
    image_height: u32,
) -> EllipseFrame {
    if !aspect.is_finite() || aspect <= 0. || image_width == 0 || image_height == 0 {
        return frame;
    }
    let (iw, ih) = (f64::from(image_width), f64::from(image_height));
    let (min, max) = (f64::from(MIN_SIZE), 1.);
    // Sizes as fractions of the image.
    let mut width = f64::from(frame.width);
    let mut height = f64::from(frame.height);

    match axis {
        Axis::Vertical => {
            let wanted = aspect * width * iw / ih;
            height = wanted.clamp(min, max);
            if height != wanted {
                width = (height * ih / (aspect * iw)).clamp(min, max);
            }
        }
        Axis::Horizontal => {
            let wanted = height * ih / (aspect * iw);
            width = wanted.clamp(min, max);
            if width != wanted {
                height = (aspect * width * iw / ih).clamp(min, max);
            }
        }
    }

    let center_x = f64::from(frame.x) + f64::from(frame.width) / 2.;
    let center_y = f64::from(frame.y) + f64::from(frame.height) / 2.;
    clamp(EllipseFrame {
        x: (center_x - width / 2.) as f32,
        y: (center_y - height / 2.) as f32,
        width: width as f32,
        height: height as f32,
    })
}

/// One drag in progress. The frame at the start of the drag is kept so every
/// update is computed from the original shape instead of accumulating error.
#[derive(Clone, Copy, Debug)]
struct EllipseDrag {
    kind: EllipseDragKind,
    start_pointer: Point<Pixels>,
    start_frame: EllipseFrame,
}

impl EllipseDrag {
    fn new(kind: EllipseDragKind, position: Point<Pixels>, frame: EllipseFrame) -> Self {
        Self {
            kind,
            start_pointer: position,
            start_frame: frame,
        }
    }

    fn update(self, position: Point<Pixels>, image_bounds: Bounds<Pixels>) -> EllipseFrame {
        let width = image_bounds.size.width.as_f32();
        let height = image_bounds.size.height.as_f32();
        if width <= 0. || height <= 0. {
            return self.start_frame;
        }

        let dx = (position.x.as_f32() - self.start_pointer.x.as_f32()) / width;
        let dy = (position.y.as_f32() - self.start_pointer.y.as_f32()) / height;

        match self.kind {
            EllipseDragKind::Move => move_frame(self.start_frame, dx, dy),
            EllipseDragKind::Resize(handle) => resize_frame(self.start_frame, handle, dx, dy),
        }
    }
}

fn move_frame(frame: EllipseFrame, dx: f32, dy: f32) -> EllipseFrame {
    clamp(EllipseFrame {
        x: frame.x + dx,
        y: frame.y + dy,
        ..frame
    })
}

fn resize_frame(frame: EllipseFrame, handle: ResizeHandle, dx: f32, dy: f32) -> EllipseFrame {
    let mut left = frame.x;
    let mut top = frame.y;
    let mut right = frame.x + frame.width;
    let mut bottom = frame.y + frame.height;

    if matches!(
        handle,
        ResizeHandle::TopLeft | ResizeHandle::Left | ResizeHandle::BottomLeft
    ) {
        left = (left + dx).clamp(0., right - MIN_SIZE);
    }
    if matches!(
        handle,
        ResizeHandle::TopRight | ResizeHandle::Right | ResizeHandle::BottomRight
    ) {
        right = (right + dx).clamp(left + MIN_SIZE, 1.);
    }
    if matches!(
        handle,
        ResizeHandle::TopLeft | ResizeHandle::Top | ResizeHandle::TopRight
    ) {
        top = (top + dy).clamp(0., bottom - MIN_SIZE);
    }
    if matches!(
        handle,
        ResizeHandle::BottomLeft | ResizeHandle::Bottom | ResizeHandle::BottomRight
    ) {
        bottom = (bottom + dy).clamp(top + MIN_SIZE, 1.);
    }

    EllipseFrame {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

fn clamp(frame: EllipseFrame) -> EllipseFrame {
    let width = frame.width.clamp(MIN_SIZE, 1.);
    let height = frame.height.clamp(MIN_SIZE, 1.);
    EllipseFrame {
        x: frame.x.clamp(0., 1. - width),
        y: frame.y.clamp(0., 1. - height),
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: f32, y: f32, width: f32, height: f32) -> EllipseFrame {
        EllipseFrame {
            x,
            y,
            width,
            height,
        }
    }

    fn assert_frame(actual: EllipseFrame, expected: EllipseFrame) {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        assert!(
            close(actual.x, expected.x)
                && close(actual.y, expected.y)
                && close(actual.width, expected.width)
                && close(actual.height, expected.height),
            "{actual:?} != {expected:?}"
        );
    }

    #[test]
    fn fitting_changes_the_edited_dimension_around_the_centre() {
        // Square image: the pixel aspect is height / width of the frame.
        let start = frame(0.3, 0.3, 0.4, 0.4);
        assert_frame(
            fit_aspect(start, 1.5, Axis::Vertical, 100, 100),
            frame(0.3, 0.2, 0.4, 0.6),
        );
        assert_frame(
            fit_aspect(start, 0.5, Axis::Vertical, 100, 100),
            frame(0.3, 0.4, 0.4, 0.2),
        );
        assert_frame(
            fit_aspect(start, 0.5, Axis::Horizontal, 100, 100),
            frame(0.1, 0.3, 0.8, 0.4),
        );
    }

    #[test]
    fn fitting_moves_the_ellipse_to_stay_inside() {
        let start = frame(0.0, 0.5, 0.4, 0.4);
        assert_frame(
            fit_aspect(start, 2., Axis::Vertical, 100, 100),
            frame(0.0, 0.2, 0.4, 0.8),
        );
    }

    #[test]
    fn fitting_changes_the_other_dimension_when_the_edited_one_does_not_fit() {
        // Asking for 4:1 on a 0.4 wide frame would need 1.6 of height: it
        // takes the whole height and narrows to keep the aspect.
        let start = frame(0.3, 0.3, 0.4, 0.4);
        let fitted = fit_aspect(start, 4., Axis::Vertical, 100, 100);
        assert_frame(fitted, frame(0.375, 0., 0.25, 1.));
        assert!((pixel_aspect(fitted, 100, 100) - 4.).abs() < 1e-5);

        // Too thin: the height stays at the minimum and the width grows.
        let fitted = fit_aspect(start, 0.05, Axis::Vertical, 100, 100);
        assert!((fitted.height - MIN_SIZE).abs() < 1e-5);
        assert!((pixel_aspect(fitted, 100, 100) - 0.05).abs() < 1e-4);
    }

    #[test]
    fn fitting_uses_image_pixels() {
        // In a 200×100 image, a frame of 0.4 × 0.4 is 80×40 px.
        let start = frame(0.3, 0.3, 0.4, 0.4);
        let fitted = fit_aspect(start, 1., Axis::Vertical, 200, 100);
        assert_frame(fitted, frame(0.3, 0.1, 0.4, 0.8));
        assert!((pixel_aspect(fitted, 200, 100) - 1.).abs() < 1e-5);
    }

    #[test]
    fn an_impossible_aspect_gets_as_close_as_it_can() {
        let start = frame(0.3, 0.3, 0.4, 0.4);
        let fitted = fit_aspect(start, 100., Axis::Vertical, 100, 100);
        assert_frame(fitted, frame(0.485, 0., MIN_SIZE, 1.));
        assert!(pixel_aspect(fitted, 100, 100) < 100.);
    }

    #[test]
    fn moving_clamps_the_ellipse_to_the_image() {
        assert_eq!(
            move_frame(frame(0.2, 0.2, 0.4, 0.4), 0.8, 0.8),
            frame(0.6, 0.6, 0.4, 0.4)
        );
        assert_eq!(
            move_frame(frame(0.2, 0.2, 0.4, 0.4), -0.8, -0.8),
            frame(0., 0., 0.4, 0.4)
        );
    }

    #[test]
    fn resizing_keeps_the_opposite_edge_fixed_and_stays_inside() {
        let start = frame(0.2, 0.2, 0.4, 0.4);
        assert_eq!(
            resize_frame(start, ResizeHandle::TopLeft, -1., -1.),
            frame(0., 0., 0.6, 0.6)
        );
        assert_eq!(
            resize_frame(start, ResizeHandle::BottomRight, 1., 1.),
            frame(0.2, 0.2, 0.8, 0.8)
        );
    }

    #[test]
    fn resizing_never_collapses_the_ellipse() {
        let start = frame(0.2, 0.2, 0.4, 0.4);
        let resized = resize_frame(start, ResizeHandle::TopLeft, 10., 10.);
        assert!((resized.width - MIN_SIZE).abs() < 1e-5);
        assert!((resized.height - MIN_SIZE).abs() < 1e-5);
        assert!((resized.x + resized.width - 0.6).abs() < 1e-5);
        assert!((resized.y + resized.height - 0.6).abs() < 1e-5);
    }
}
