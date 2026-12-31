//! Named states to look at without a window: `--snap out.png --scene NAME`.
//!
//! Only with the `tooling` feature, which has the headless renderer.

use std::time::Duration;

use string_art_session::import::decode;
use string_art_session::settings::{Colors, Mode, SelectionCriterion, SettingField};

use crate::app::State;
use crate::import::DragHover;

type Scene = (&'static str, fn(&mut State));

pub const ALL: &[Scene] = &[
    ("settings", |s| add_sample(s, 480, 360)),
    ("advanced", |s| {
        add_sample(s, 300, 420);
        let image = &mut s.images[0];
        image.advanced_open = true;
        image
            .workspace
            .set_criterion(SelectionCriterion::SquaredError);
        image.workspace.toggle_lock();
    }),
    ("computing", |s| {
        add_sample(s, 480, 360);
        add_sample(s, 200, 200);
        compute(s);
    }),
    ("white-on-black", |s| {
        add_sample(s, 480, 360);
        s.images[0].workspace.set_colors(Colors::WhiteOnBlack);
        compute(s);
    }),
    ("palette", |s| {
        add_sample(s, 480, 360);
        s.images[0].workspace.set_mode(Mode::Multi);
    }),
    ("rings", |s| {
        add_sample(s, 480, 360);
        let image = &mut s.images[0];
        image.advanced_open = true;
        image.factors_open[1] = true;
        let workspace = &mut image.workspace;
        workspace.set_mode(Mode::Multi);
        workspace.set_field(SettingField::Rings, 5.);
        workspace.set_ring_factor(1, 2, 0.4);
    }),
    ("multicolor", |s| {
        add_sample(s, 480, 360);
        s.images[0].workspace.set_mode(Mode::Multi);
        compute(s);
    }),
    ("picker", |s| {
        add_sample(s, 480, 360);
        add_sample(s, 200, 300);
        let _ = s.picker.open();
    }),
    ("drag", |s| {
        s.drag = Some(DragHover::Accepted {
            name: Some("photo.png".into()),
        });
    }),
    ("drag-rejected", |s| {
        s.drag = Some(DragHover::Rejected {
            name: "notes.txt".into(),
        });
    }),
    ("error", |s| {
        let message = string_art_session::import::unsupported_file_message("notes.txt");
        s.import_failed(message, 0.);
    }),
];

/// A shaded ball, in a format simple enough to write by hand.
pub fn sample(width: usize, height: usize) -> Vec<u8> {
    let mut file = format!("P6\n{width} {height}\n255\n").into_bytes();
    for y in 0..height {
        for x in 0..width {
            let u = x as f32 / width as f32 * 2. - 1.;
            let v = y as f32 / height as f32 * 2. - 1.;
            let inside = u.hypot(v) < 0.7;
            let shade = ((u + v + 1.4) / 2.8 * 255.) as u8;
            file.extend(if inside {
                [shade, shade / 2, 60]
            } else {
                [235, 230, 220]
            });
        }
    }
    file
}

pub fn add_sample(s: &mut State, width: usize, height: usize) {
    let name = format!("ball-{width}x{height}.ppm");
    let image = decode(name, &sample(width, height)).expect("the sample is an image");
    s.add_image(image);
}

/// Runs a small computation of the last image to its end.
fn compute(s: &mut State) {
    let Some(image) = s.images.last_mut() else {
        return;
    };
    let workspace = &mut image.workspace;
    workspace.set_field(SettingField::Nails, 180.);
    workspace.set_field(SettingField::Threads, 1500.);
    workspace.start();
    while image.workspace.needs_tick() {
        image.tick(true);
        std::thread::sleep(Duration::from_millis(5));
    }
}
