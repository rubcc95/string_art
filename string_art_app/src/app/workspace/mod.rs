//! One workspace: an imported image and everything derived from it.

mod computation;
mod ellipse;
mod live;
mod prepare;
mod run;
mod settings;
mod tabs;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, Render, Subscription, Window, div, prelude::*,
};
use rust_i18n::t;

use crate::import::ImportedImage;
use crate::ui;
use crate::units;

use super::AppView;
use super::settings::{Axis, Settings, SettingsPanel, SettingsPanelEvent};

use prepare::Preparation;

pub(crate) use ellipse::EllipseState;

/// Something the global shell needs to know about a workspace.
#[derive(Clone, Copy, Debug)]
pub(crate) enum WorkspaceEvent {
    ComputationCreated,
}

pub(crate) struct Workspace {
    image: ImportedImage,
    settings: Settings,
    ellipse: EllipseState,
    panel: Entity<SettingsPanel>,
    _settings_subscription: Subscription,
    /// Repaints this workspace when the start button gains or loses focus.
    start_focus_subscriptions: Vec<Subscription>,
    computations: Vec<ComputationTab>,
    /// `None` shows the settings view. Computations are selected by index.
    active: Option<usize>,
    preparation: Preparation,
    /// Tabs created while the board was still being built, in creation order.
    pending_tabs: Vec<usize>,
    /// Whether the task that polls the running computations is alive.
    polling: bool,
}

/// One computation started from an image's settings.
pub(crate) struct ComputationTab {
    number: usize,
    /// The settings the computation was started with.
    settings: Settings,
    state: ComputationState,
    /// The computation, once launched. It stays after the end: its ring holds
    /// the result.
    run: Option<run::Run>,
    preview: Option<live::Preview>,
}

#[derive(Clone, Debug)]
enum ComputationState {
    PreparingBoard,
    Running,
    Paused,
    Finished,
    Stopped,
    Failed(String),
}

impl ComputationTab {
    /// The name is resolved on every render, so it follows a language change
    /// instead of being frozen when the tab is created.
    pub(super) fn name(&self) -> String {
        t!("computation.name", number = self.number).to_string()
    }
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

impl Workspace {
    pub fn new(image: ImportedImage, cx: &mut Context<Self>) -> Self {
        let mut settings = Settings::new(units::current());
        settings.set_image_aspect(image.width, image.height);
        let panel = cx.new(|cx| SettingsPanel::new(settings, cx));
        let subscription = cx.subscribe(&panel, |this, _, event, cx| match *event {
            SettingsPanelEvent::Changed(settings) => this.on_settings_changed(settings, cx),
            SettingsPanelEvent::Released => this.commit_image(cx),
        });

        let preparation = Self::start_preparation(cx);

        let mut workspace = Self {
            image,
            settings,
            ellipse: EllipseState::default(),
            panel,
            _settings_subscription: subscription,
            start_focus_subscriptions: Vec::new(),
            computations: Vec::new(),
            active: None,
            preparation,
            pending_tabs: Vec::new(),
            polling: false,
        };

        workspace.preparation.request_image(
            workspace.image.rgba.clone(),
            workspace.image_key(),
            workspace.settings,
        );

        #[cfg(panic = "abort")]
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(crate::guard::CRASH_POLL)
                    .await;
                let alive = this.update(cx, |this, cx| {
                    if this.preparation.crashed() {
                        this.recover_preparation(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        workspace
    }

    /// Starts a background preparation loop and the task that applies its
    /// results to this workspace.
    fn start_preparation(cx: &mut Context<Self>) -> Preparation {
        let (results, results_rx) = async_channel::unbounded();
        let preparation = Preparation::new(cx.background_executor().clone(), results);
        cx.spawn(async move |this, cx| {
            while let Ok(prepared) = results_rx.recv().await {
                if this
                    .update(cx, |this, cx| this.apply_prepared(prepared, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        preparation
    }

    /// The thread of the preparation loop died (a panic with abort). Its job
    /// will never report back: fail what was waiting for it and start a new
    /// loop. The job is not retried; the same input would likely panic again
    /// and take another thread with it. The next change of the user starts a
    /// new one.
    #[cfg(panic = "abort")]
    fn recover_preparation(&mut self, cx: &mut Context<Self>) {
        let message = t!("prepare.error.internal").to_string();
        self.preparation = Self::start_preparation(cx);
        self.preparation.fail(message.clone());
        for index in self.pending_tabs.drain(..) {
            if let Some(tab) = self.computations.get_mut(index) {
                tab.state = ComputationState::Failed(message.clone());
            }
        }
        cx.notify();
    }

    pub fn image(&self) -> &ImportedImage {
        &self.image
    }

    pub fn computation_count(&self) -> usize {
        self.computations.len()
    }

    fn on_settings_changed(&mut self, settings: Settings, cx: &mut Context<Self>) {
        let structural_changed = settings.structural() != self.settings.structural();
        let edited = settings.edited_axis(&self.settings);
        let resolution_changed = settings.pixels() != self.settings.pixels();
        self.settings = settings;
        if let (false, Some(axis)) = (settings.lock_aspect, edited) {
            self.follow_physical_size(axis, cx);
        }
        if resolution_changed && !self.panel.read(cx).is_dragging(cx) {
            self.commit_image(cx);
        }
        // While a drag is moving the crop or the resolution, the new image is
        // requested on release, with the settings of that moment.
        let dragging = self.ellipse.is_dragging() || self.panel.read(cx).is_dragging(cx);
        let awaits_release = dragging && self.preparation.requested_key() != Some(self.image_key());
        if structural_changed && !awaits_release {
            self.schedule_current();
        }
        cx.notify();
    }

    /// With the aspect unlocked, the physical size sets the proportion and the
    /// ellipse follows it, changing the dimension the user edited. If the
    /// ellipse cannot take that proportion, the form is corrected to the one
    /// it reached.
    ///
    /// The prepared image is requested at once for typed values and when the
    /// slider is released for drags, as when the ellipse is dragged.
    fn follow_physical_size(&mut self, axis: Axis, cx: &mut Context<Self>) {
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
            self.panel
                .update(cx, |panel, cx| panel.correct_aspect(kept, reached, cx));
        }

        if !self.panel.read(cx).is_dragging(cx) {
            self.commit_image(cx);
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

    /// What the prepared image must match: the ellipse and the resolution.
    pub(super) fn image_key(&self) -> prepare::ImageKey {
        prepare::ImageKey {
            frame: self.ellipse.frame,
            pixels: self.settings.pixels(),
        }
    }

    /// Requests the prepared image for the current ellipse and resolution,
    /// once a drag (of the ellipse or of a slider) ends or a value is typed.
    /// Nothing happens when that image is the one already requested.
    pub(super) fn commit_image(&mut self, cx: &mut Context<Self>) {
        let key = self.image_key();
        if self.preparation.requested_key() == Some(key) {
            return;
        }
        self.preparation
            .request_image(self.image.rgba.clone(), key, self.settings);
        cx.notify();
    }

    fn apply_prepared(&mut self, prepared: prepare::Prepared, cx: &mut Context<Self>) {
        match self.preparation.apply(prepared) {
            prepare::Applied::Ignored | prepare::Applied::ImageOnly => {}

            prepare::Applied::Failed(message) => {
                for index in self.pending_tabs.drain(..) {
                    if let Some(tab) = self.computations.get_mut(index) {
                        tab.state = ComputationState::Failed(message.clone());
                    }
                }
                cx.notify();
            }

            prepare::Applied::Ready(mut computation) => {
                prepare::apply_runtime_settings(&mut computation, self.settings);

                if let Some(index) = self.pending_tabs.first().copied() {
                    self.pending_tabs.remove(0);
                    if let Some(tab) = self.computations.get_mut(index) {
                        tab.settings = self.settings;
                        tab.launch(computation, cx.background_executor());
                    }
                    self.ensure_polling(cx);
                    self.schedule_current();
                } else {
                    self.preparation.set_ready(computation);
                }

                cx.notify();
            }
        }
    }

    pub(super) fn commit_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.commit(window, cx));
    }

    pub(super) fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_settings(window, cx);
        self.active = None;
        cx.notify();
    }

    fn content(&mut self, split: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self
            .active
            .filter(|&active| active < self.computations.len())
        {
            None => self.settings_view(split, window, cx).into_any_element(),
            Some(active) => self.computation_view(active, window, cx),
        }
    }

    fn split_layout(window: &Window) -> bool {
        let width = window.viewport_size().width;
        let mobile = width < ui::MOBILE_MAX_WIDTH;
        let rail = !mobile && width < ui::FULL_SIDEBAR_MIN_WIDTH;
        let sidebar_width = if rail {
            ui::SIDEBAR_RAIL_WIDTH
        } else {
            ui::SIDEBAR_WIDTH
        };
        !mobile && width - sidebar_width >= ui::SETTINGS_SPLIT_MIN_WIDTH
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let split = Self::split_layout(window);
        let mut main = div().flex_1().min_w_0().min_h_0().flex().flex_col();

        if !self.computations.is_empty() {
            main = main.child(self.computation_tabs(cx));
        }

        main.child(self.content(split, window, cx))
    }
}

impl AppView {
    pub(super) fn workspace(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(index) = self.active_workspace else {
            return div().into_any_element();
        };
        let Some(workspace) = self.workspaces.get(index).cloned() else {
            return div().into_any_element();
        };

        let width = window.viewport_size().width;
        let mobile = width < ui::MOBILE_MAX_WIDTH;
        let rail = !mobile && width < ui::FULL_SIDEBAR_MIN_WIDTH;

        let trailing = if mobile {
            self.image_switcher(&workspace, cx).into_any_element()
        } else {
            div().into_any_element()
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.title_bar(trailing, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(!mobile, |body| {
                        body.child(self.image_sidebar(index, rail, window, cx))
                    })
                    .child(workspace),
            )
            .into_any_element()
    }
}
