//! Ellipse state for one workspace: frame, hover, arrows and drag; and the
//! geometry of the overlay that edits it.

use std::f32::consts::TAU;

use crate::settings::Axis;

/// Half-width of the invisible resize ring around the ellipse outline.
const EDGE_HIT_SIZE: f32 = 20.;
/// Smallest ellipse size, as a fraction of the image.
const MIN_SIZE: f32 = 0.03;

/// A position in window points.
pub type Position = (f32, f32);

/// A rectangle in window points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Bounds {
    /// The largest rectangle with the aspect of `width × height` centred in
    /// `self`: where an image shown whole is painted.
    pub fn contain(self, width: f32, height: f32) -> Self {
        if width <= 0. || height <= 0. {
            return Self::default();
        }
        let scale = (self.width / width).min(self.height / height).max(0.);
        let (width, height) = (width * scale, height * scale);
        Self {
            x: self.x + (self.width - width) / 2.,
            y: self.y + (self.height - height) / 2.,
            width,
            height,
        }
    }

    pub fn center(self) -> Position {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }

    pub fn is_empty(self) -> bool {
        self.width <= 0. || self.height <= 0.
    }
}

/// Position and size of the ellipse, as fractions of the displayed image.
///
/// [`EllipseFrame::FULL`] makes the ellipse fill the whole image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EllipseFrame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl EllipseFrame {
    /// The ellipse inscribed in the whole image.
    pub const FULL: Self = Self {
        x: 0.,
        y: 0.,
        width: 1.,
        height: 1.,
    };

    /// The ellipse on an image painted at `image`.
    pub fn bounds(self, image: Bounds) -> Bounds {
        Bounds {
            x: image.x + image.width * self.x,
            y: image.y + image.height * self.y,
            width: image.width * self.width,
            height: image.height * self.height,
        }
    }
}

/// One of the eight resize arrows around the ellipse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeHandle {
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
    TopLeft,
    Top,
    TopRight,
}

impl ResizeHandle {
    /// At 45° intervals, starting on the right.
    pub const ALL: [Self; 8] = [
        Self::Right,
        Self::BottomRight,
        Self::Bottom,
        Self::BottomLeft,
        Self::Left,
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
    ];

    /// Index of this arrow in [`Self::ALL`].
    pub fn index(self) -> usize {
        self as usize
    }

    /// Parametric angle of the anchor on the ellipse.
    pub fn angle(self) -> f32 {
        TAU * self.index() as f32 / Self::ALL.len() as f32
    }
}

/// What a drag on the ellipse is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EllipseDragKind {
    Move,
    Resize(ResizeHandle),
}

/// Pointer event of the overlay.
#[derive(Clone, Copy, Debug)]
pub enum EllipsePointerEvent {
    Down {
        kind: EllipseDragKind,
        position: Position,
    },
    Move {
        position: Position,
        image_bounds: Bounds,
    },
    Hover(Option<ResizeHandle>),
    Up,
}

/// What pressing at `position` starts, if anything.
pub fn hit_test(position: Position, ellipse: Bounds) -> Option<EllipseDragKind> {
    if let Some(handle) = resize_target(position, ellipse) {
        return Some(EllipseDragKind::Resize(handle));
    }
    let (rx, ry) = (ellipse.width / 2., ellipse.height / 2.);
    if ellipse.is_empty() {
        return None;
    }
    let center = ellipse.center();
    let u = (position.0 - center.0) / rx;
    let v = (position.1 - center.1) / ry;
    (u * u + v * v <= 1.).then_some(EllipseDragKind::Move)
}

/// The nearest resize anchor when the pointer is within 20 points of the
/// ellipse on either side of its outline.
pub fn resize_target(position: Position, ellipse: Bounds) -> Option<ResizeHandle> {
    if ellipse.is_empty() {
        return None;
    }
    let (rx, ry) = (ellipse.width / 2., ellipse.height / 2.);
    let center = ellipse.center();
    let (x, y) = (position.0 - center.0, position.1 - center.1);
    let (u, v) = (x / rx, y / ry);

    // First-order approximation of the distance to the ellipse using the
    // gradient of its implicit equation. It is accurate close to the outline.
    let gradient = (2. * u / rx).hypot(2. * v / ry);
    if gradient <= f32::EPSILON {
        return None;
    }
    let distance = (u * u + v * v - 1.).abs() / gradient;
    if distance > EDGE_HIT_SIZE.min(rx.min(ry) * 0.5) {
        return None;
    }

    let to_anchor = |handle: &ResizeHandle| {
        let (sin, cos) = handle.angle().sin_cos();
        (x - rx * cos).hypot(y - ry * sin)
    };
    ResizeHandle::ALL
        .into_iter()
        .min_by(|a, b| to_anchor(a).total_cmp(&to_anchor(b)))
}

/// Everything the overlay needs to know about this workspace's ellipse.
pub struct EllipseState {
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
pub fn pixel_aspect(frame: EllipseFrame, image_width: u32, image_height: u32) -> f64 {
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
pub fn fit_aspect(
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
    start_pointer: Position,
    start_frame: EllipseFrame,
}

impl EllipseDrag {
    fn new(kind: EllipseDragKind, position: Position, frame: EllipseFrame) -> Self {
        Self {
            kind,
            start_pointer: position,
            start_frame: frame,
        }
    }

    fn update(self, position: Position, image_bounds: Bounds) -> EllipseFrame {
        let width = image_bounds.width;
        let height = image_bounds.height;
        if width <= 0. || height <= 0. {
            return self.start_frame;
        }

        let dx = (position.0 - self.start_pointer.0) / width;
        let dy = (position.1 - self.start_pointer.1) / height;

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

    #[test]
    fn the_outline_resizes_and_the_inside_moves() {
        let ellipse = Bounds {
            x: 100.,
            y: 100.,
            width: 400.,
            height: 200.,
        };
        assert_eq!(hit_test((300., 200.), ellipse), Some(EllipseDragKind::Move));
        assert_eq!(
            hit_test((505., 202.), ellipse),
            Some(EllipseDragKind::Resize(ResizeHandle::Right))
        );
        assert_eq!(resize_target((300., 95.), ellipse), Some(ResizeHandle::Top));
        assert_eq!(hit_test((105., 105.), ellipse), None);
    }

    #[test]
    fn an_image_is_shown_whole_and_centred() {
        let area = Bounds {
            x: 10.,
            y: 0.,
            width: 100.,
            height: 100.,
        };
        let shown = area.contain(200., 100.);
        assert_eq!(
            shown,
            Bounds {
                x: 10.,
                y: 25.,
                width: 100.,
                height: 50.
            }
        );
    }
}
