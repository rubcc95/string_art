//! The image with the ellipse the computation draws over it.
//!
//! What is outside the ellipse is darkened, every nail is marked, and dragging
//! moves the ellipse or resizes it by one of its eight arrows. The geometry and
//! the drag itself belong to the session.

use std::f32::consts::TAU;

use rune::{Cursor, Curve, Easing, El, FillRule, LineCap, Path, Phase, Shape, SurfaceFit, col, el};
use string_art_session::workspace::{
    Bounds, EllipseFrame, EllipsePointerEvent, ResizeHandle, hit_test, resize_target,
};

use crate::app::{ImageView, State};
use crate::theme;

/// Smallest radius, in points, at which a nail is still visible when the image
/// is much larger than its preview.
const MIN_NAIL_RADIUS: f32 = 1.5;
/// Length of the double-headed resize arrows.
const ARROW_LENGTH: f32 = 28.;
/// Length of each arrowhead.
const ARROW_HEAD: f32 = 8.;
/// Half the width of each arrowhead.
const ARROW_SPREAD: f32 = 5.;
/// Seconds the arrows take to appear and to go.
const ARROW_FADE: f32 = 0.5;
/// Distance from the end of an axis to its control point, for a cubic Bézier
/// approximation of a quarter of an ellipse.
const HANDLE: f32 = 0.552_284_8;

/// Inputs that affect the rendered ellipse mask and nail markers.
#[derive(Clone, Copy, PartialEq)]
pub struct MaskKey {
    pub picture: (u32, u32),
    pub frame: EllipseFrame,
    pub nails: usize,
    pub nail_radius: f32,
}

/// Where the image and its ellipse are painted in an element of a given size.
#[derive(Clone, Copy)]
struct Placement {
    image_size: (f32, f32),
    frame: EllipseFrame,
}

impl Placement {
    fn image(self, width: f32, height: f32) -> Bounds {
        Bounds {
            x: 0.,
            y: 0.,
            width,
            height,
        }
        .contain(self.image_size.0, self.image_size.1)
    }

    fn ellipse(self, width: f32, height: f32) -> Bounds {
        self.frame.bounds(self.image(width, height))
    }
}

pub fn editor(image: usize, view: &ImageView) -> El {
    let picture = view.workspace.image().preview.dimensions();
    let state = view.workspace.ellipse();
    let settings = view.workspace.settings();
    let placement = Placement {
        image_size: (picture.0 as f32, picture.1 as f32),
        frame: state.frame,
    };
    let nails = settings.nail_count;
    // Relative to the ellipse, so it does not depend on the units.
    let nail_radius = (settings.nail_radius / settings.width).value;
    let mask_rev = view.mask_rev(MaskKey {
        picture,
        frame: state.frame,
        nails,
        nail_radius,
    });

    let send = move |s: &mut State, event: EllipsePointerEvent| {
        if let Some(view) = s.images.get_mut(image) {
            view.workspace.ellipse_pointer(&event);
        }
    };
    let layer = || el().pin(Some(0.), Some(0.), Some(0.), Some(0.));
    let arrows = ResizeHandle::ALL
        .into_iter()
        .enumerate()
        .map(|(index, handle)| {
            let opacity = if state.hover == Some(handle) {
                1.
            } else if !state.arrows_seen[index] {
                0.35
            } else {
                0.
            };
            layer()
                .key(format!("arrow-{index}"))
                .inert()
                .opacity(opacity)
                .opacity_motion(Curve::tween(ARROW_FADE, Easing::EASE_OUT))
                .shape_with(move |[w, h], _| arrow(placement.ellipse(w, h), handle))
        });

    col()
        .key("ellipse")
        .pixels_fit(&view.picture, SurfaceFit::Fit)
        .cursor(if state.hover.is_some() {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
        .on_drag(move |s: &mut State, drag, _| {
            let position = (drag.x, drag.y);
            let event = match drag.phase {
                Phase::Down => {
                    let Some(kind) = hit_test(position, placement.ellipse(drag.w, drag.h)) else {
                        return;
                    };
                    EllipsePointerEvent::Down { kind, position }
                }
                Phase::Move => EllipsePointerEvent::Move {
                    position,
                    image_bounds: placement.image(drag.w, drag.h),
                },
                Phase::Up => EllipsePointerEvent::Up,
            };
            send(s, event);
        })
        .on_pointer_move_local(move |s: &mut State, pointer, _| {
            if !pointer.pressing {
                let ellipse = placement.ellipse(pointer.w, pointer.h);
                let target = resize_target((pointer.x, pointer.y), ellipse);
                send(s, EllipsePointerEvent::Hover(target));
            }
        })
        .on_hover_change(move |s: &mut State, inside, _| {
            if !inside {
                send(s, EllipsePointerEvent::Hover(None));
            }
        })
        .child(
            layer()
                .inert()
                .key("mask")
                .shape_with_rev(mask_rev, move |[w, h], _, shape| {
                    mask(
                        shape,
                        placement.image(w, h),
                        placement.ellipse(w, h),
                        nails,
                        nail_radius,
                    )
                }),
        )
        .children(arrows)
}

/// Darkens everything outside the ellipse and marks the nails, at the same
/// positions `string_art::Ellipse` uses.
fn mask(
    shape: Shape,
    image: Bounds,
    ellipse: Bounds,
    nails: usize,
    nail_radius: f32,
) -> Shape {
    if ellipse.is_empty() {
        return shape;
    }
    let colors = theme::overlay();
    let (right, bottom) = (image.x + image.width, image.y + image.height);
    let outside = Path::new()
        .move_to([image.x, image.y])
        .line_to([right, image.y])
        .line_to([right, bottom])
        .line_to([image.x, bottom])
        .close();
    let shape = shape.fill_path_with(
        &add_ellipse(outside, ellipse),
        FillRule::EvenOdd,
        colors.mask,
    );

    let (cx, cy) = ellipse.center();
    let radius = (nail_radius * ellipse.width).max(MIN_NAIL_RADIUS);
    (0..nails).fold(shape, |shape, nail| {
        let (sin, cos) = (TAU * nail as f32 / nails as f32).sin_cos();
        let (x, y) = (
            cx + ellipse.width / 2. * cos,
            cy + ellipse.height / 2. * sin,
        );
        let side = 2. * radius;
        shape.rounded_rect([x - radius, y - radius, side, side], radius, colors.nail)
    })
}

fn add_ellipse(path: Path, ellipse: Bounds) -> Path {
    let (cx, cy) = ellipse.center();
    let (rx, ry) = (ellipse.width / 2., ellipse.height / 2.);
    let (hx, hy) = (rx * HANDLE, ry * HANDLE);
    path.move_to([cx + rx, cy])
        .cubic_to([cx + rx, cy + hy], [cx + hx, cy + ry], [cx, cy + ry])
        .cubic_to([cx - hx, cy + ry], [cx - rx, cy + hy], [cx - rx, cy])
        .cubic_to([cx - rx, cy - hy], [cx - hx, cy - ry], [cx, cy - ry])
        .cubic_to([cx + hx, cy - ry], [cx + rx, cy - hy], [cx + rx, cy])
        .close()
}

/// A double-headed arrow centred on the outline of the ellipse, along its
/// normal.
fn arrow(ellipse: Bounds, handle: ResizeHandle) -> Shape {
    if ellipse.is_empty() {
        return Shape::new();
    }
    let (rx, ry) = (ellipse.width / 2., ellipse.height / 2.);
    let (cx, cy) = ellipse.center();
    let (sin, cos) = handle.angle().sin_cos();
    let (x, y) = (cx + rx * cos, cy + ry * sin);
    let length = (cos / rx).hypot(sin / ry);
    let (dx, dy) = (cos / rx / length, sin / ry / length);

    // From a tip, `along` the arrow and `across` it.
    let point = |sign: f32, along: f32, across: f32| {
        let along = sign * (ARROW_LENGTH / 2. - along);
        [x + dx * along - dy * across, y + dy * along + dx * across]
    };
    let mut path = Path::new()
        .move_to(point(-1., 0., 0.))
        .line_to(point(1., 0., 0.));
    for sign in [-1., 1.] {
        path = path
            .move_to(point(sign, ARROW_HEAD, ARROW_SPREAD))
            .line_to(point(sign, 0., 0.))
            .line_to(point(sign, ARROW_HEAD, -ARROW_SPREAD));
    }
    let colors = theme::overlay();
    Shape::new()
        .stroke_path(&path, 5., LineCap::Round, colors.arrow_halo)
        .stroke_path(&path, 2.25, LineCap::Round, colors.arrow)
}
