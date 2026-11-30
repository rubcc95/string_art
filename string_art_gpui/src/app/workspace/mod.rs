//! One workspace: an imported image and everything derived from it.

mod ellipse;
mod prepare;
mod settings;
mod tabs;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, Render, Subscription, Window, div, prelude::*,
};
use rust_i18n::t;

use crate::import::ImportedImage;
use crate::ui;

use super::AppView;
use super::settings::{Settings, SettingsPanel, SettingsPanelEvent};

use prepare::{Preparation, PreparedComputation};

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
}

/// One computation started from an image's settings.
pub(crate) struct ComputationTab {
    number: usize,
    /// The settings the computation was started with.
    #[allow(dead_code)] // Used once computations actually run.
    settings: Settings,
    /// Ready-to-run computation, once the background job finishes.
    #[allow(dead_code)] // Consumed by the render driver.
    computation: Option<PreparedComputation>,
    state: ComputationState,
}

#[derive(Clone, Debug)]
enum ComputationState {
    PreparingBoard,
    Ready,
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
        let mut settings = Settings::default();
        settings.set_image_aspect(image.width, image.height);
        let panel = cx.new(|cx| SettingsPanel::new(settings, cx));
        let subscription = cx.subscribe(&panel, |this, _, event, cx| {
            let SettingsPanelEvent::Changed(settings) = *event;
            this.on_settings_changed(settings, cx);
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
        };

        workspace.preparation.request_image(
            workspace.image.rgba.clone(),
            workspace.ellipse.frame,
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
        self.settings = settings;
        if structural_changed {
            self.schedule_current();
        }
        cx.notify();
    }

    /// Requests the preparation for the current frame and settings, reusing the
    /// prepared image when it is still valid.
    fn schedule_current(&mut self) {
        if self.preparation.has_image_for(self.ellipse.frame) {
            self.preparation.request_computation(self.settings);
        } else {
            self.preparation.request_image(
                self.image.rgba.clone(),
                self.ellipse.frame,
                self.settings,
            );
        }
    }

    /// Called when a drag on the ellipse ends. Only the image changes, so this
    /// never regenerates the image when the frame did not move.
    pub(super) fn commit_ellipse(&mut self, cx: &mut Context<Self>) {
        if self.preparation.requested_frame() == Some(self.ellipse.frame) {
            return;
        }
        self.preparation
            .request_image(self.image.rgba.clone(), self.ellipse.frame, self.settings);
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
                        tab.computation = Some(computation);
                        tab.state = ComputationState::Ready;
                    }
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
        match self.active.and_then(|active| self.computations.get(active)) {
            None => self.settings_view(split, window, cx).into_any_element(),
            Some(computation) => {
                let message = match &computation.state {
                    ComputationState::PreparingBoard => t!("workspace.preparing_board").to_string(),
                    ComputationState::Ready => t!("workspace.empty").to_string(),
                    ComputationState::Failed(message) => message.clone(),
                };
                ui::empty_state(computation.name(), message).into_any_element()
            }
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
