//! One workspace: an imported image and everything derived from it.

mod computation;
mod ellipse;
mod prepare;
mod preview;
mod run;
mod suggest;

use rust_i18n::t;
use web_time::Instant;

use crate::i18n;
use crate::import::ImportedImage;
use crate::memory;
use crate::pool::Pool;
use crate::raster::Canvas;
use crate::settings::{
    Axis, Colors, DitherSpace, Mode, SelectionCriterion, SettingField, Settings, Tracing,
};
use crate::units;

pub use ellipse::{
    Bounds, EllipseDragKind, EllipseFrame, EllipsePointerEvent, EllipseState, Position,
    ResizeHandle, hit_test, resize_target,
};
pub use preview::PreviewImage;

use preview::Preview;

use prepare::{Applied, Content, ImageKey, Preparation, PreparedComputation, Stage};
use run::{DriverStatus, Run};
use suggest::Search;

pub struct Workspace {
    pool: Pool,
    image: ImportedImage,
    settings: Settings,
    ellipse: EllipseState,
    /// Whether the pointer is dragging a slider of the form.
    dragging_slider: bool,
    computations: Vec<ComputationTab>,
    /// `None` shows the settings view. Computations are selected by index.
    active: Option<usize>,
    preparation: Preparation,
    /// The search of the colors of the palette, if one is running.
    search: Option<Search>,
    /// Tabs created while the board was still being built, in creation order.
    pending_tabs: Vec<usize>,
}

/// One computation started from an image's settings.
pub struct ComputationTab {
    number: usize,
    /// The settings the computation was started with.
    settings: Settings,
    state: ComputationState,
    /// What the board is waiting for, and for how long, while it is prepared.
    stage: Stage,
    created: Instant,
    waited: u64,
    /// The computation, once launched. It stays after the end: its ring holds
    /// the result.
    run: Option<Run>,
    preview: Option<Preview>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComputationState {
    PreparingBoard,
    Running,
    Paused,
    Finished,
    Stopped,
    Failed(String),
}

impl Workspace {
    pub fn new(image: ImportedImage, pool: Pool) -> Self {
        let mut settings = Settings::new(units::current());
        settings.set_image_aspect(image.width, image.height);
        let mut workspace = Self {
            preparation: Preparation::new(pool.clone()),
            pool,
            image,
            settings,
            ellipse: EllipseState::default(),
            dragging_slider: false,
            computations: Vec::new(),
            active: None,
            search: None,
            pending_tabs: Vec::new(),
        };
        workspace.commit_image();
        workspace
    }

    pub fn image(&self) -> &ImportedImage {
        &self.image
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn ellipse(&self) -> &EllipseState {
        &self.ellipse
    }

    pub fn computations(&self) -> &[ComputationTab] {
        &self.computations
    }

    /// The computation on screen, or `None` for the settings.
    pub fn active(&self) -> Option<usize> {
        self.active
    }

    pub fn show(&mut self, computation: Option<usize>) {
        self.active = computation.filter(|&index| index < self.computations.len());
    }

    // ---- Settings ----

    /// Applies a typed value.
    pub fn set_field(&mut self, field: SettingField, value: f64) {
        self.change(|settings| settings.apply(field, value));
    }

    /// Applies a value of a slider being dragged. The prepared image waits
    /// for [`Self::release_field`].
    pub fn drag_field(&mut self, field: SettingField, value: f64) {
        self.dragging_slider = true;
        self.set_field(field, value);
    }

    /// A slider was released after a drag.
    pub fn release_field(&mut self) {
        if std::mem::take(&mut self.dragging_slider) {
            self.commit_image();
        }
    }

    pub fn toggle_lock(&mut self) {
        self.change(|settings| settings.lock_aspect = !settings.lock_aspect);
    }

    pub fn set_cached(&mut self, cached: bool) {
        self.change(|settings| settings.cached = cached);
    }

    pub fn set_tracing(&mut self, tracing: Tracing) {
        self.change(|settings| settings.tracing = tracing);
    }

    pub fn set_criterion(&mut self, criterion: SelectionCriterion) {
        self.change(|settings| settings.criterion = criterion);
    }

    pub fn set_dither_space(&mut self, space: DitherSpace) {
        self.change(|settings| settings.multi.dither_space = space);
    }

    /// How much a ring counts for a thread of the palette before it opens.
    pub fn set_ring_factor(&mut self, thread: usize, ring: usize, factor: f64) {
        self.change(|settings| settings.multi.set_ring_factor(thread, ring, factor));
    }

    pub fn set_colors(&mut self, colors: Colors) {
        self.change(|settings| settings.mono.colors = colors);
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.change(|settings| settings.mode = mode);
    }

    /// Color of the board, with several threads.
    pub fn set_board(&mut self, color: [u8; 3]) {
        self.change(|settings| settings.multi.board = color);
    }

    /// Picks the thread of the palette the form edits.
    pub fn select_thread(&mut self, thread: usize) {
        self.change(|settings| settings.multi.select(thread));
    }

    /// Color of the selected thread of the palette.
    pub fn set_thread_color(&mut self, color: [u8; 3]) {
        self.change(|settings| settings.multi.thread_mut().color = color);
    }

    pub fn add_thread(&mut self) {
        self.change(|settings| settings.multi.add());
    }

    /// Removes the selected thread of the palette.
    pub fn remove_thread(&mut self) {
        self.change(|settings| settings.multi.remove());
    }

    /// Starts looking for the colors that suit the image, which replace the
    /// palette when they are found.
    pub fn suggest_colors(&mut self) {
        let (rgba, frame) = (self.image.rgba.clone(), self.ellipse.frame);
        let search = Search::start(&self.pool, rgba, frame, &self.settings.multi);
        self.search = Some(search);
    }

    pub fn is_suggesting(&self) -> bool {
        self.search.is_some()
    }

    pub fn set_units(&mut self, units: units::UnitSystem) {
        self.settings.units = units;
    }

    fn change(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings;
        change(&mut self.settings);
        let settings = self.settings;
        if settings == before {
            return;
        }

        if let (false, Some(axis)) = (settings.lock_aspect, settings.edited_axis(&before)) {
            self.follow_physical_size(axis);
        }
        let image_changed =
            settings.pixels() != before.pixels() || Content::of(&settings) != Content::of(&before);
        if image_changed && !self.dragging_slider {
            self.commit_image();
        }
        // While a drag is moving the crop or the resolution, the new image is
        // requested on release, with the settings of that moment.
        let dragging = self.ellipse.is_dragging() || self.dragging_slider;
        let awaits_release = dragging && self.preparation.requested_key() != Some(self.image_key());
        if settings.structural() != before.structural() && !awaits_release {
            self.schedule_current();
        }
    }

    /// With the aspect unlocked, the physical size sets the proportion and the
    /// ellipse follows it, changing the dimension the user edited. If the
    /// ellipse cannot take that proportion, the form is corrected to the one
    /// it reached.
    ///
    /// The prepared image is requested at once for typed values and when the
    /// slider is released for drags, as when the ellipse is dragged.
    fn follow_physical_size(&mut self, axis: Axis) {
        let (width, height) = (self.image.width, self.image.height);
        let wanted = f64::from(self.settings.aspect());
        let frame = self.ellipse.frame;
        if (ellipse::pixel_aspect(frame, width, height) - wanted).abs() <= 1e-5 {
            return;
        }

        let fitted = ellipse::fit_aspect(frame, wanted, axis, width, height);
        self.ellipse.frame = fitted;

        let reached = ellipse::pixel_aspect(fitted, width, height);
        if (reached - wanted).abs() > 1e-4 * wanted {
            let kept = match axis {
                Axis::Horizontal => Axis::Vertical,
                Axis::Vertical => Axis::Horizontal,
            };
            self.settings.set_aspect_keeping(kept, reached);
        }

        if !self.dragging_slider {
            self.commit_image();
        }
    }

    // ---- Ellipse ----

    /// Applies a pointer event of the overlay. Returns whether anything
    /// visible changed.
    pub fn ellipse_pointer(&mut self, event: &EllipsePointerEvent) -> bool {
        let was_dragging = self.ellipse.is_dragging();
        let changed = self.ellipse.pointer(event);
        if changed {
            self.sync_ellipse_aspect();
        }
        if was_dragging && !self.ellipse.is_dragging() {
            self.commit_image();
        }
        changed
    }

    /// Copies the aspect ratio of the resized ellipse to the physical size of
    /// the work, so the drawing is never stretched. Moving the ellipse does
    /// not change the ratio and therefore does nothing here.
    fn sync_ellipse_aspect(&mut self) {
        let aspect = ellipse::pixel_aspect(self.ellipse.frame, self.image.width, self.image.height);
        if !aspect.is_finite() || (f64::from(self.settings.aspect()) - aspect).abs() <= 1e-5 {
            return;
        }
        let before = self.settings;
        self.settings.set_ellipse_aspect(aspect);
        // The new crop is requested when the drag ends, with everything else.
        let awaits_release = self.ellipse.is_dragging()
            && self.preparation.requested_key() != Some(self.image_key());
        if self.settings.structural() != before.structural() && !awaits_release {
            self.schedule_current();
        }
    }

    // ---- Preparation ----

    /// What the prepared image must match: the ellipse, the resolution and what
    /// is read of it.
    fn image_key(&self) -> ImageKey {
        ImageKey {
            frame: self.ellipse.frame,
            pixels: self.settings.pixels(),
            content: Content::of(&self.settings),
        }
    }

    /// Requests the prepared image for the current ellipse and resolution,
    /// once a drag (of the ellipse or of a slider) ends or a value is typed.
    /// Nothing happens when that image is the one already requested.
    fn commit_image(&mut self) {
        let key = self.image_key();
        if self.preparation.requested_key() != Some(key) {
            self.preparation
                .request_image(self.image.rgba.clone(), key, self.settings);
        }
    }

    /// Requests the preparation for the current frame and settings, reusing the
    /// prepared image when it is still valid.
    fn schedule_current(&mut self) {
        let key = self.image_key();
        if self.preparation.has_image_for(key) {
            self.preparation.request_computation(self.settings);
        } else {
            self.preparation
                .request_image(self.image.rgba.clone(), key, self.settings);
        }
    }

    /// Returns whether anything visible changed.
    fn apply_prepared(&mut self, prepared: prepare::Prepared) -> bool {
        match self.preparation.apply(prepared) {
            Applied::Ignored | Applied::ImageOnly => false,
            Applied::Failed(message) => {
                let failed = !self.pending_tabs.is_empty();
                for index in self.pending_tabs.drain(..) {
                    if let Some(tab) = self.computations.get_mut(index) {
                        tab.state = ComputationState::Failed(message.clone());
                    }
                }
                failed
            }
            Applied::Ready(computation) => {
                if self.pending_tabs.is_empty() {
                    self.preparation.set_ready(computation);
                    return false;
                }
                let index = self.pending_tabs.remove(0);
                if let Some(tab) = self.computations.get_mut(index) {
                    tab.settings = self.settings;
                    tab.launch(computation, &self.pool);
                }
                self.schedule_current();
                true
            }
        }
    }

    // ---- Computations ----

    /// Why the current settings can never fit in the memory budget, whatever
    /// else is loaded. Whether they fit next to the other tabs is only known
    /// when the board is built, and reported there.
    pub fn memory_shortfall(&self) -> Option<String> {
        let (width, height) = self.settings.resolution();
        let needed = prepare::build::computation_bytes(&self.settings, self.settings.pixels())?
            .checked_add(Canvas::bytes(width, height))?;
        (needed > memory::limit()).then(|| {
            t!(
                "settings.memory_exceeded",
                needed = memory::format_mib(needed),
                limit = memory::format_mib(memory::limit())
            )
            .to_string()
        })
    }

    /// Starts a computation with the current settings and shows it.
    pub fn start(&mut self) {
        if self.memory_shortfall().is_some() {
            return;
        }
        let settings = self.settings;
        let ready = if self.preparation.is_ready_for(self.image_key()) {
            self.preparation.take_ready()
        } else {
            None
        };
        let index = self.computations.len();
        self.computations
            .push(ComputationTab::new(index + 1, settings));

        match ready {
            Some(computation) => {
                self.computations[index].launch(computation, &self.pool);
                self.schedule_current();
            }
            None => {
                self.pending_tabs.push(index);
                if !self.preparation.is_pending() {
                    self.schedule_current();
                }
            }
        }
        self.active = Some(index);
    }

    pub fn toggle_pause(&mut self, computation: usize) {
        if let Some(tab) = self.computations.get_mut(computation) {
            tab.toggle_pause();
        }
    }

    /// Stops a computation for good. What was drawn stays. One whose board is
    /// still being prepared never starts, and the board is given up if no other
    /// computation waits for it.
    pub fn stop(&mut self, computation: usize) {
        if let Some(waiting) = self.pending_tabs.iter().position(|&i| i == computation) {
            self.pending_tabs.remove(waiting);
            if self.pending_tabs.is_empty() {
                self.preparation.cancel();
            }
        }
        if let Some(tab) = self.computations.get_mut(computation) {
            tab.stop();
        }
    }

    /// The newest preview image of a computation, if it changed since the last
    /// call. The caller owns the pixels, which can be large.
    pub fn take_preview(&mut self, computation: usize) -> Option<PreviewImage> {
        self.computations
            .get_mut(computation)?
            .preview
            .as_mut()?
            .take_image()
    }

    /// Picks up what the other threads did since the last call. Never blocks.
    /// `shown` says whether the user is looking at this workspace: only then
    /// is the preview drawn. Returns whether anything visible changed.
    pub fn tick(&mut self, shown: bool) -> bool {
        let mut changed = match self.preparation.poll() {
            Some(prepared) => self.apply_prepared(prepared),
            None => false,
        };
        if let Some(colors) = self.search.as_ref().and_then(Search::poll) {
            self.search = None;
            self.change(|settings| settings.multi.set_colors(&colors));
            changed = true;
        }
        let stage = self.preparation.stage();
        for &index in &self.pending_tabs {
            if let Some(tab) = self.computations.get_mut(index) {
                changed |= tab.wait(stage);
            }
        }
        for (index, tab) in self.computations.iter_mut().enumerate() {
            changed |= tab.poll(shown && self.active == Some(index));
        }
        changed
    }

    /// Whether [`Self::tick`] has to be called again soon.
    pub fn needs_tick(&self) -> bool {
        self.preparation.is_busy()
            || self.search.is_some()
            || self
                .computations
                .iter()
                .enumerate()
                .any(|(index, tab)| tab.needs_polling(self.active == Some(index)))
    }
}

impl ComputationTab {
    fn new(number: usize, settings: Settings) -> Self {
        Self {
            number,
            settings,
            state: ComputationState::PreparingBoard,
            stage: Stage::default(),
            created: Instant::now(),
            waited: 0,
            run: None,
            preview: None,
        }
    }

    pub fn name(&self) -> String {
        t!("computation.name", number = self.number).to_string()
    }

    pub fn state(&self) -> &ComputationState {
        &self.state
    }

    /// The state, as shown to the user.
    pub fn status(&self) -> String {
        match &self.state {
            ComputationState::PreparingBoard => {
                let stage = self.stage.label();
                if self.waited == 0 {
                    return stage;
                }
                let seconds = i18n::format_display_number(self.waited as f64);
                t!("workspace.preparing_time", stage = stage, seconds = seconds).to_string()
            }
            ComputationState::Running => t!("computation.state.running").to_string(),
            ComputationState::Paused => t!("computation.state.paused").to_string(),
            ComputationState::Finished => t!("computation.state.finished").to_string(),
            ComputationState::Stopped => t!("computation.state.stopped").to_string(),
            ComputationState::Failed(message) => message.clone(),
        }
    }

    /// Lines drawn and lines of the whole work, as shown to the user.
    pub fn progress(&self) -> String {
        let (done, total) = self
            .run
            .as_ref()
            .map_or((0, 0), |run| (run.published(), run.total()));
        t!(
            "computation.progress",
            done = i18n::format_display_number(done as f64),
            total = i18n::format_display_number(total as f64)
        )
        .to_string()
    }

    /// Whether it can be stopped: also while its board is prepared.
    pub fn is_stoppable(&self) -> bool {
        self.is_controllable() || self.state == ComputationState::PreparingBoard
    }

    /// Whether it can be paused, resumed and stopped.
    pub fn is_controllable(&self) -> bool {
        matches!(
            self.state,
            ComputationState::Running | ComputationState::Paused
        )
    }

    /// Notes what its board is waiting for. Returns whether that changes what
    /// is shown.
    fn wait(&mut self, stage: Stage) -> bool {
        let before = (self.stage, self.waited);
        self.stage = stage;
        self.waited = self.created.elapsed().as_secs();
        before != (self.stage, self.waited)
    }

    /// Starts computing with the prepared board.
    fn launch(&mut self, mut computation: PreparedComputation, pool: &Pool) {
        computation.set_ring_factors(&self.settings);
        let rect = computation.rect();
        let threads = self.settings.threads;
        let total = threads as usize;
        let decay = prepare::build::decay_from(self.settings, rect);
        // Dropped before the message is made, which reports what is left.
        let started = Canvas::try_new(rect.width, rect.height)
            .and_then(|canvas| Some((canvas, Run::start(pool, computation, decay, threads)?)));
        let Some((canvas, run)) = started else {
            let needed = Canvas::bytes(rect.width, rect.height) + Run::bytes(total);
            self.state = ComputationState::Failed(
                t!(
                    "computation.error.memory",
                    needed = memory::format_mib(needed),
                    available = memory::format_mib(memory::available())
                )
                .to_string(),
            );
            return;
        };
        self.run = Some(run);
        self.preview = Some(Preview::new(
            canvas,
            &self.settings,
            rect.width,
            rect.height,
        ));
        self.state = ComputationState::Running;
    }

    /// Picks up what the driver did since the last tick. Returns whether
    /// anything visible changed.
    fn poll(&mut self, shown: bool) -> bool {
        let Some(run) = &mut self.run else {
            return false;
        };
        let status = run.status();
        let mut changed = false;

        if matches!(
            self.state,
            ComputationState::Running | ComputationState::Paused
        ) {
            let state = match status {
                DriverStatus::Running => None,
                DriverStatus::Finished => Some(ComputationState::Finished),
                DriverStatus::Stopped => Some(ComputationState::Stopped),
                DriverStatus::Failed => Some(ComputationState::Failed(
                    t!("computation.error.internal").to_string(),
                )),
            };
            if let Some(state) = state {
                self.state = state;
                changed = true;
            }
        }

        if let Some(preview) = &mut self.preview {
            if shown {
                changed |= preview.update(run);
            }
            // The status is read before the count, so a finished driver has
            // published everything it ever will.
            if status != DriverStatus::Running {
                preview.release_if_complete(run.published());
            }
        }
        changed
    }

    /// Whether the run can still change what this tab shows.
    fn needs_polling(&self, shown: bool) -> bool {
        match self.state {
            ComputationState::Running => true,
            ComputationState::Paused => false,
            _ => shown && self.preview.as_ref().is_some_and(Preview::is_live),
        }
    }

    fn toggle_pause(&mut self) {
        let Some(run) = &self.run else {
            return;
        };
        match self.state {
            ComputationState::Running => {
                run.pause();
                self.state = ComputationState::Paused;
            }
            ComputationState::Paused => {
                run.resume();
                self.state = ComputationState::Running;
            }
            _ => {}
        }
    }

    fn stop(&mut self) {
        if !self.is_stoppable() {
            return;
        }
        if let Some(run) = &self.run {
            run.stop();
        }
        self.state = ComputationState::Stopped;
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::import::decode;

    fn workspace(width: u32, height: u32) -> Workspace {
        let image = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x ^ y) as u8, x as u8, y as u8])
        });
        let mut bytes = Cursor::new(Vec::new());
        image
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("failed to encode the test image");
        let image = decode("test.png", &bytes.into_inner()).expect("the image should decode");
        let mut workspace = Workspace::new(image, Pool::new());
        workspace.set_field(SettingField::Nails, 64.);
        workspace.set_field(SettingField::MinDistance, 4.);
        workspace.set_field(SettingField::ResolutionWidth, 128.);
        workspace.set_field(SettingField::Threads, 200.);
        // Thick enough for the preview to show the pure colors of the threads.
        workspace.set_field(SettingField::ThreadWidth, 0.3);
        workspace
    }

    fn tick_until(workspace: &mut Workspace, done: impl Fn(&Workspace) -> bool) {
        let start = Instant::now();
        while !done(workspace) {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            workspace.tick(true);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_preview_is_painted_with_the_colors_of_the_computation() {
        let mut workspace = workspace(64, 48);
        for (index, colors) in Colors::ALL.into_iter().enumerate() {
            workspace.set_colors(colors);
            workspace.start();
            tick_until(&mut workspace, |w| {
                w.computations()[index].state() == &ComputationState::Finished
            });
            tick_until(&mut workspace, |w| !w.needs_tick());

            let image = workspace.take_preview(index).expect("no preview");
            let count = |gray: u8| {
                let color = [gray, gray, gray, 255];
                image.pixels.chunks_exact(4).filter(|p| *p == color).count()
            };
            let [board, thread] = [colors.board()[0], colors.thread()[0]].map(count);
            assert!(thread > 0 && board > thread, "{colors:?}: {board} {thread}");
        }
    }

    #[test]
    fn several_threads_are_painted_with_their_colors() {
        let mut workspace = workspace(64, 48);
        workspace.set_mode(Mode::Multi);
        workspace.set_board([10, 20, 30]);
        for index in 0..workspace.settings().multi.threads().len() {
            workspace.select_thread(index);
            workspace.set_field(SettingField::ThreadWidth, 0.3);
        }
        workspace.start();
        tick_until(&mut workspace, |w| {
            w.computations()[0].state() == &ComputationState::Finished
        });
        tick_until(&mut workspace, |w| !w.needs_tick());

        let image = workspace.take_preview(0).expect("no preview");
        let shows = |[r, g, b]: [u8; 3]| image.pixels.chunks_exact(4).any(|p| p == [r, g, b, 255]);
        assert!(shows([10, 20, 30]), "no board");
        let threads = workspace.settings().multi.threads();
        let shown = threads.iter().filter(|t| shows(t.color)).count();
        assert!(shown > 2, "{shown} colors");
    }

    #[test]
    fn the_suggested_colors_replace_the_palette() {
        let mut workspace = workspace(64, 48);
        workspace.set_mode(Mode::Multi);
        while workspace.settings().multi.can_remove() {
            workspace.remove_thread();
        }
        workspace.set_thread_color([255, 205, 0]);
        workspace.suggest_colors();
        assert!(workspace.is_suggesting() && workspace.needs_tick());
        tick_until(&mut workspace, |w| !w.is_suggesting());
        // The image is almost black.
        let palette = workspace.settings().palette();
        let colors: Vec<[u8; 3]> = palette.iter().map(|t| t.color).collect();
        assert_eq!(colors, [[0; 3]]);
    }

    #[test]
    fn each_mode_keeps_its_own_threads() {
        let mut workspace = workspace(64, 48);
        workspace.set_field(SettingField::ThreadOpacity, 0.5);
        workspace.set_mode(Mode::Multi);
        assert_eq!(
            workspace.preparation.requested_key(),
            Some(workspace.image_key())
        );
        workspace.select_thread(1);
        workspace.set_field(SettingField::ThreadOpacity, 0.7);
        let opacities = |w: &Workspace| -> Vec<f32> {
            let palette = w.settings().palette();
            palette.iter().map(|t| t.style.opacity).collect()
        };
        assert_eq!(opacities(&workspace), [1., 0.7, 1., 1., 1.]);
        workspace.set_mode(Mode::Mono);
        assert_eq!(opacities(&workspace), [0.5]);
    }

    #[test]
    fn changing_the_colors_requests_new_weights() {
        let mut workspace = workspace(64, 48);
        let before = workspace.preparation.requested_key();
        workspace.set_colors(Colors::WhiteOnBlack);
        let after = workspace.preparation.requested_key();
        assert_ne!(before, after);
        assert_eq!(after, Some(workspace.image_key()));
    }

    #[test]
    fn starting_before_the_board_is_ready_waits_for_it_and_draws_every_line() {
        let mut workspace = workspace(64, 48);
        workspace.start();
        assert_eq!(workspace.active(), Some(0));
        assert_eq!(
            workspace.computations()[0].state(),
            &ComputationState::PreparingBoard
        );
        tick_until(&mut workspace, |w| {
            w.computations()[0].state() == &ComputationState::Finished
        });
        tick_until(&mut workspace, |w| !w.needs_tick());

        let tab = &workspace.computations()[0];
        assert_eq!(tab.run.as_ref().unwrap().published(), 200);
        let image = workspace.take_preview(0).unwrap();
        assert_eq!(
            image.pixels.len(),
            (image.width * image.height * 4) as usize
        );
        assert!(image.pixels.chunks_exact(4).any(|p| p == [0, 0, 0, 255]));
        assert!(workspace.take_preview(0).is_none());
    }

    #[test]
    fn a_prepared_board_starts_at_once_and_the_next_one_is_prepared() {
        let mut workspace = workspace(64, 64);
        tick_until(&mut workspace, |w| !w.needs_tick());
        workspace.start();
        assert_eq!(
            workspace.computations()[0].state(),
            &ComputationState::Running
        );
        tick_until(&mut workspace, |w| !w.needs_tick());
        workspace.start();
        assert_eq!(
            workspace.computations()[1].state(),
            &ComputationState::Running
        );
    }

    #[test]
    fn stopping_while_the_board_is_prepared_gives_it_up() {
        let mut workspace = workspace(64, 64);
        // Enough work not to end between two ticks.
        workspace.set_mode(Mode::Multi);
        workspace.set_field(SettingField::ResolutionWidth, 2048.);
        workspace.start();
        tick_until(&mut workspace, |w| {
            w.computations()[0].stage == Stage::Colors
        });
        assert!(workspace.computations()[0].is_stoppable());
        workspace.stop(0);
        assert!(!workspace.computations()[0].is_stoppable());

        // The next one does not get stuck behind the one given up.
        workspace.set_field(SettingField::ResolutionWidth, 128.);
        workspace.start();
        tick_until(&mut workspace, |w| {
            w.computations()[1].state() == &ComputationState::Finished
        });
        let state = workspace.computations()[0].state();
        assert_eq!(state, &ComputationState::Stopped);
    }

    #[test]
    fn the_same_board_can_be_started_again_after_giving_it_up() {
        let mut workspace = workspace(64, 64);
        workspace.start();
        workspace.stop(0);
        tick_until(&mut workspace, |w| !w.needs_tick());
        workspace.start();
        tick_until(&mut workspace, |w| {
            w.computations()[1].state() == &ComputationState::Finished
        });
    }

    #[test]
    fn stopping_keeps_the_lines_and_frees_the_tab() {
        let mut workspace = workspace(64, 64);
        workspace.set_field(SettingField::Threads, 100_000.);
        workspace.start();
        tick_until(&mut workspace, |w| {
            w.computations()[0]
                .preview
                .as_ref()
                .is_some_and(|p| p.has_image())
        });
        workspace.toggle_pause(0);
        assert_eq!(
            workspace.computations()[0].state(),
            &ComputationState::Paused
        );
        workspace.stop(0);
        assert!(!workspace.computations()[0].is_controllable());
        tick_until(&mut workspace, |w| !w.needs_tick());
        assert!(workspace.take_preview(0).is_some());
    }

    #[test]
    fn resizing_the_ellipse_changes_the_physical_size() {
        let mut workspace = workspace(100, 100);
        let image_bounds = Bounds {
            x: 0.,
            y: 0.,
            width: 100.,
            height: 100.,
        };
        workspace.ellipse_pointer(&EllipsePointerEvent::Down {
            kind: EllipseDragKind::Resize(ResizeHandle::Bottom),
            position: (50., 100.),
        });
        assert!(workspace.ellipse_pointer(&EllipsePointerEvent::Move {
            position: (50., 50.),
            image_bounds,
        }));
        workspace.ellipse_pointer(&EllipsePointerEvent::Up);
        assert!((workspace.settings().aspect() - 0.5).abs() < 1e-4);
        assert_eq!(
            workspace.preparation.requested_key(),
            Some(workspace.image_key())
        );
    }

    #[test]
    fn an_unlocked_size_reshapes_the_ellipse_on_release() {
        let mut workspace = workspace(100, 100);
        workspace.toggle_lock();
        let requested = workspace.preparation.requested_key();
        let half = SettingField::Height.value(workspace.settings()) / 2.;
        workspace.drag_field(SettingField::Height, half);
        assert!((workspace.ellipse().frame.height - 0.5).abs() < 1e-3);
        assert_eq!(workspace.preparation.requested_key(), requested);
        workspace.release_field();
        assert_eq!(
            workspace.preparation.requested_key(),
            Some(workspace.image_key())
        );
    }
}
