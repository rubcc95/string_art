//! The window without a window: what the user does and what changes.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Runtime};
use string_art_session::settings::{
    Colors, DitherSpace, Mode, SelectionCriterion, SettingField, Tracing,
};
use string_art_session::workspace::{ComputationState, EllipseFrame};

use crate::app::{ImageView, State};
use crate::import::DragHover;
use crate::scenes::{add_sample, sample};

struct Window {
    runtime: Runtime<State>,
    now: f64,
}

impl Window {
    fn new(width: f32) -> Self {
        Self::sized(width, 1600.)
    }

    fn sized(width: f32, height: f32) -> Self {
        let mut runtime =
            crate::application().headless_runtime((width, height), Env::new(true, 1.));
        runtime.frame(0.);
        Self { runtime, now: 0. }
    }

    fn with_image(width: f32) -> Self {
        Self::new(width).and_image()
    }

    fn and_image(mut self) -> Self {
        add_sample(&mut self.runtime.state, 200, 100);
        self.runtime.invalidate();
        self.frame();
        self
    }

    /// Lets the timers of the application run.
    fn frame(&mut self) {
        // Twice, so that what a handler changed is drawn.
        for _ in 0..2 {
            self.now += 0.05;
            self.runtime.frame(self.now);
        }
    }

    fn wait(&mut self, done: impl Fn(&State) -> bool) {
        let start = Instant::now();
        while !done(&self.runtime.state) {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            std::thread::sleep(Duration::from_millis(5));
            self.frame();
        }
    }

    fn click(&mut self, key: &str) {
        self.runtime.click(key);
        self.frame();
    }

    fn press_key(&mut self, key: Key) {
        self.runtime.key(KeyEvent::from(key));
        self.frame();
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.runtime.pointer_move(from.0, from.1);
        self.runtime.pointer_down(from.0, from.1);
        self.frame();
        self.runtime.pointer_move(to.0, to.1);
        self.frame();
        self.runtime.pointer_up(to.0, to.1);
        self.frame();
    }

    fn shows(&self, key: &str) -> bool {
        self.runtime.find(key).is_some()
    }

    fn rect(&self, key: &str) -> [f32; 4] {
        self.runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no element {key}"))
            .rect
    }

    fn image(&self) -> &ImageView {
        &self.runtime.state.images[0]
    }

    fn value(&self, field: SettingField) -> f64 {
        field.value(self.image().workspace.settings())
    }
}

fn slot(field: SettingField) -> usize {
    SettingField::ALL.iter().position(|f| *f == field).unwrap()
}

fn temporary(name: &str, contents: &[u8]) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("string-art-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(name);
    std::fs::write(&path, contents).unwrap();
    path
}

#[test]
fn dropping_an_image_imports_it_and_shows_its_settings() {
    let mut window = Window::new(1280.);
    assert!(window.shows("import-image"));
    let file = temporary("ball.ppm", &sample(64, 32));

    window
        .runtime
        .drag_files(vec![file.clone()], Some((600., 300.)));
    window.frame();
    assert_eq!(
        window.runtime.state.drag,
        Some(DragHover::Accepted {
            name: Some("ball.ppm".into())
        })
    );
    assert!(window.shows("drag-overlay"));

    window.runtime.drop_files(vec![file], Some((600., 300.)));
    window.wait(|s| !s.images.is_empty());
    assert_eq!(window.runtime.state.drag, None);
    assert_eq!(window.image().workspace.image().width, 64);
    assert!(window.shows("start"));
    assert!(window.shows("image-sidebar"));
}

#[test]
fn a_file_that_is_not_an_image_is_refused_and_explained() {
    let mut window = Window::new(1280.);
    let file = PathBuf::from("notes.txt");
    window
        .runtime
        .drag_files(vec![file.clone()], Some((600., 300.)));
    window.frame();
    assert!(matches!(
        window.runtime.state.drag,
        Some(DragHover::Rejected { .. })
    ));
    window.runtime.drop_files(vec![file], Some((600., 300.)));
    window.frame();
    assert!(window.shows("toast-1"));
    assert!(!window.runtime.state.import.is_busy());

    // It closes on its own.
    for _ in 0..100 {
        window.frame();
    }
    assert!(!window.shows("toast-1"));
}

#[test]
fn a_typed_number_is_applied_with_enter_and_when_leaving_the_field() {
    let mut window = Window::with_image(1280.);
    let nails = format!("number-{}", slot(SettingField::Nails));
    window.click(&nails);
    let select_all = KeyEvent {
        key: Key::Text("a".into()),
        mods: rune::Mods {
            ctrl: true,
            ..Default::default()
        },
    };
    window.runtime.key(select_all.clone());
    window.press_key(Key::Text("123".into()));
    assert_ne!(window.value(SettingField::Nails), 123.);
    window.press_key(Key::Enter);
    assert_eq!(window.value(SettingField::Nails), 123.);

    window.runtime.key(select_all);
    window.press_key(Key::Text("150".into()));
    window.click("advanced");
    assert_eq!(window.value(SettingField::Nails), 150.);
}

#[test]
fn a_slider_changes_its_value() {
    let mut window = Window::with_image(1280.);
    let before = window.value(SettingField::Threads);
    let [x, y, w, h] = window.rect(&format!("slider-{}", slot(SettingField::Threads)));
    window.drag((x + w * 0.5, y + h / 2.), (x + w * 0.9, y + h / 2.));
    let (_, max) = SettingField::Threads.range(window.image().workspace.settings());
    let after = window.value(SettingField::Threads);
    assert!(after > before && after < max, "{before} -> {after}");
}

#[test]
fn the_colors_are_applied() {
    let mut window = Window::with_image(1280.);
    let [x, y, w, h] = window.rect("colors");
    let light = (x + w * 0.9, y + h / 2.);
    window.drag(light, light);
    assert_eq!(
        window.image().workspace.settings().mono.colors,
        Colors::WhiteOnBlack
    );
}

#[test]
fn the_palette_is_edited_with_several_threads() {
    let mut window = Window::with_image(1280.);
    assert!(!window.shows("palette"));
    let [x, y, w, h] = window.rect("mode");
    let several = (x + w * 0.9, y + h / 2.);
    window.drag(several, several);
    let multi = |window: &Window| {
        let settings = window.image().workspace.settings();
        assert_eq!(settings.mode, Mode::Multi);
        settings.multi
    };
    assert!(window.shows("palette"));
    let threads = multi(&window).threads().len();

    window.click("add-thread");
    assert_eq!(multi(&window).threads().len(), threads + 1);
    window.click("remove-thread");
    assert_eq!(multi(&window).threads().len(), threads);
    window.click("thread-1");
    assert_eq!(multi(&window).selected(), 1);

    window.click("suggest-colors");
    window.wait(|s| !s.images[0].workspace.is_suggesting());
    window.click("thread-1");

    // A suggested color for the thread and another one for the board.
    let before = multi(&window);
    window.click("thread-color");
    window.click("swatch3");
    assert_ne!(multi(&window).threads()[1].color, before.threads()[1].color);
    window.press_key(Key::Escape);
    assert!(!window.shows("color-picker"));
    window.click("board-color");
    window.click("swatch0");
    assert_eq!(multi(&window).board, [0; 3]);
}

#[test]
fn the_advanced_options_are_applied() {
    let mut window = Window::with_image(1280.);
    assert!(!window.shows("cached"));
    window.click("advanced");
    let cached = window.image().workspace.settings().cached;
    window.click("cached");
    assert_ne!(window.image().workspace.settings().cached, cached);

    let [x, y, w, h] = window.rect("tracing");
    let antialiased = (x + w * 0.9, y + h / 2.);
    window.drag(antialiased, antialiased);
    assert_eq!(
        window.image().workspace.settings().tracing,
        Tracing::Antialiased
    );

    let alpha = format!("field-{}", slot(SettingField::Alpha));
    assert!(!window.shows(&alpha));
    let [x, y, w, h] = window.rect("criterion");
    window.drag((x + w * 0.9, y + h / 2.), (x + w * 0.9, y + h / 2.));
    assert_eq!(
        window.image().workspace.settings().criterion,
        SelectionCriterion::SquaredError
    );
    assert!(window.shows(&alpha));
}

#[test]
fn the_weights_are_edited_with_several_threads() {
    // High enough for the whole form: what is out of sight gets no clicks.
    let mut window = Window::sized(1280., 3000.).and_image();
    window.click("advanced");
    assert!(!window.shows("weights"));
    window.runtime.state.images[0]
        .workspace
        .set_mode(Mode::Multi);
    window.runtime.invalidate();
    window.frame();
    let [x, y, w, h] = window.rect("dither-space");
    let oklab = (x + w * 0.9, y + h / 2.);
    window.drag(oklab, oklab);
    let multi = window.image().workspace.settings().multi;
    assert_eq!(multi.dither_space, DitherSpace::OkLab);

    // The dithering alone has no softness.
    let softness = format!("field-{}", slot(SettingField::Softness));
    assert!(window.shows(&softness));
    window.runtime.state.images[0]
        .workspace
        .set_field(SettingField::Mix, 0.);
    window.runtime.invalidate();
    window.frame();
    assert!(!window.shows(&softness));
}

#[test]
fn every_color_has_its_ring_factors() {
    let mut window = Window::sized(1280., 3000.).and_image();
    let rings = format!("field-{}", slot(SettingField::Rings));
    window.click("advanced");
    assert!(!window.shows(&rings), "only with several threads");
    let set = |window: &mut Window, field, value| {
        let workspace = &mut window.runtime.state.images[0].workspace;
        workspace.set_mode(Mode::Multi);
        workspace.set_field(field, value);
        window.runtime.invalidate();
        window.frame();
    };
    set(&mut window, SettingField::Rings, 1.);
    assert!(window.shows(&rings) && !window.shows("factors-0"));

    set(&mut window, SettingField::Rings, 3.);
    let threads = window.image().workspace.settings().multi.threads().len();
    assert!((0..threads).all(|i| window.shows(&format!("factors-{i}"))));
    assert!(!window.shows("factor-1-1"));
    window.click("factors-1");
    // The first ring is always open.
    let sliders = [0, 1, 2, 3].map(|ring| window.shows(&format!("factor-1-{ring}")));
    assert_eq!(sliders, [false, true, true, false]);
    assert!(!window.shows("factor-0-1"));

    let [x, y, w, h] = window.rect("factor-1-2");
    window.drag((x + w * 0.9, y + h / 2.), (x + w * 0.3, y + h / 2.));
    let multi = window.image().workspace.settings().multi;
    for (index, thread) in multi.threads().iter().enumerate() {
        for (ring, &factor) in thread.ring_factors.iter().enumerate() {
            assert_eq!(factor < 1., (index, ring) == (1, 2), "{index} {ring}");
        }
    }
}

#[test]
fn dragging_the_outline_resizes_the_ellipse() {
    let mut window = Window::with_image(1280.);
    let [x, y, w, h] = window.rect("ellipse");
    // The image is twice as wide as high and fills the width.
    let bottom = (x + w / 2., y + h / 2. + w / 4.);
    window.drag(bottom, (bottom.0, bottom.1 - w / 8.));
    let frame = window.image().workspace.ellipse().frame;
    assert!((frame.height - 0.75).abs() < 0.05, "{frame:?}");
    assert_eq!(frame.width, EllipseFrame::FULL.width);
    assert!(!window.image().workspace.ellipse().is_dragging());
}

#[test]
fn start_computes_and_shows_every_thread() {
    let mut window = Window::with_image(1280.);
    let workspace = &mut window.runtime.state.images[0].workspace;
    workspace.set_field(SettingField::Nails, 64.);
    workspace.set_field(SettingField::ResolutionWidth, 128.);
    workspace.set_field(SettingField::Threads, 200.);
    window.frame();
    window.click("start");
    assert_eq!(window.image().workspace.active(), Some(0));
    window.wait(|s| {
        *s.images[0].workspace.computations()[0].state() == ComputationState::Finished
            && !s.images[0].workspace.needs_tick()
    });
    window.frame();
    assert!(window.shows("preview"));
    assert_ne!(window.image().previews[0].size(), (0, 0));

    window.click("new-computation");
    assert_eq!(window.image().workspace.active(), None);
    assert!(window.shows("start"));
    window.click("t-0");
    assert_eq!(window.image().workspace.active(), Some(0));
}

#[test]
fn a_running_computation_can_be_paused_resumed_and_stopped() {
    let mut window = Window::with_image(1280.);
    let workspace = &mut window.runtime.state.images[0].workspace;
    workspace.set_field(SettingField::Nails, 220.);
    workspace.set_field(SettingField::ResolutionWidth, 512.);
    workspace.set_field(SettingField::Threads, 100_000.);
    workspace.start();
    let state = |s: &State| s.images[0].workspace.computations()[0].state().clone();
    window.wait(|s| state(s) == ComputationState::Running && !s.images[0].previews.is_empty());
    window.frame();
    window.click("pause");
    assert_eq!(state(&window.runtime.state), ComputationState::Paused);
    window.click("pause");
    assert_eq!(state(&window.runtime.state), ComputationState::Running);
    window.click("stop");
    assert_eq!(state(&window.runtime.state), ComputationState::Stopped);
}

#[test]
fn a_narrow_window_picks_images_from_a_sheet() {
    let mut window = Window::new(600.);
    add_sample(&mut window.runtime.state, 40, 40);
    add_sample(&mut window.runtime.state, 50, 40);
    window.runtime.invalidate();
    window.frame();
    assert!(!window.shows("image-sidebar"));
    assert_eq!(window.runtime.state.active, Some(1));
    window.click("image-switcher");
    assert!(window.shows("picker-import"));
    window.runtime.settle_all();
    window.click("image-0");
    assert_eq!(window.runtime.state.active, Some(0));
    assert!(!window.runtime.state.picker.is_open());
}

#[test]
fn a_computation_can_be_cancelled_while_its_board_is_prepared() {
    let mut window = Window::with_image(1280.);
    // The board waits a moment before it is built, in case of more changes.
    window.click("start");
    let state = |window: &Window| window.image().workspace.computations()[0].state().clone();
    assert_eq!(state(&window), ComputationState::PreparingBoard);
    window.click("cancel-preparation");
    assert_eq!(state(&window), ComputationState::Stopped);
    assert!(!window.shows("cancel-preparation"));
}
