//! Running computations: their live preview and their controls.
//!
//! One task per workspace polls the runs every [`POLL`] while any of them can
//! still change. On each tick the active tab draws the lines published since
//! the previous one and publishes a new image. A new image is only built once
//! the previous one was painted, so the preview never works faster than the
//! window draws, and does nothing while the workspace is not shown. The
//! computation itself never waits for any of this.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, BackgroundExecutor, Context, ObjectFit, RenderImage, Window, div, img, prelude::*,
    rgb,
};
use rust_i18n::t;

use crate::app::settings::Settings;
use crate::i18n;
use crate::memory;
use crate::raster::{Canvas, Rgb};
use crate::ui;

use super::prepare::PreparedComputation;
use super::run::{DriverStatus, Run};
use super::{ComputationState, ComputationTab, Workspace};

/// Interval between two looks at the runs.
const POLL: Duration = Duration::from_millis(40);
/// Colour of the thread.
const THREAD: Rgb = [0.; 3];
/// Colour of the board under the threads.
const BOARD: Rgb = [1.; 3];
/// Colour around the board: the background of the preview frame.
const OUTSIDE: Rgb = hex_rgb(ui::PREVIEW_BG);

const fn hex_rgb(hex: u32) -> Rgb {
    [
        ((hex >> 16) & 0xff) as f32 / 255.,
        ((hex >> 8) & 0xff) as f32 / 255.,
        (hex & 0xff) as f32 / 255.,
    ]
}

/// The preview of one run.
pub(super) struct Preview {
    /// Released once every line is drawn and none can come.
    canvas: Option<Canvas>,
    /// Thread width, in computation pixels.
    thickness: f32,
    /// Lines already drawn into the canvas.
    drawn: usize,
    /// Latest image of the canvas.
    image: Option<Arc<RenderImage>>,
    /// Image the window holds in its atlas, to be released when replaced.
    painted: Option<Arc<RenderImage>>,
}

impl Preview {
    /// Draws the lines published since the last call and builds a new image.
    /// Returns whether the image changed.
    fn update(&mut self, run: &mut Run) -> bool {
        let shown = match (&self.image, &self.painted) {
            (None, _) => true,
            (Some(image), Some(painted)) => Arc::ptr_eq(image, painted),
            (Some(_), None) => false,
        };
        let Some(canvas) = &mut self.canvas else {
            return false;
        };
        if !shown || (self.image.is_some() && run.published() <= self.drawn) {
            return false;
        }

        let (drawn, thickness) = (self.drawn, self.thickness);
        self.drawn = run.with_lines(|lines| {
            for line in lines.get(drawn..).unwrap_or_default() {
                canvas.draw_under(&line.segment, THREAD, thickness);
            }
            lines.len().max(drawn)
        });
        // Out of memory for the image: keep showing the previous one and try
        // again on the next tick.
        match canvas.to_image(BOARD, OUTSIDE) {
            Some(image) => {
                self.image = Some(image);
                true
            }
            None => false,
        }
    }

    /// The image to show, marking it as painted. The one it replaces leaves
    /// the atlas.
    fn paint(&mut self, window: &mut Window) -> Option<Arc<RenderImage>> {
        let image = self.image.clone()?;
        let replaced = match &self.painted {
            Some(painted) if Arc::ptr_eq(painted, &image) => None,
            _ => self.painted.replace(image.clone()),
        };
        if let Some(old) = replaced {
            let _ = window.drop_image(old);
        }
        Some(image)
    }
}

impl ComputationTab {
    pub(super) fn new(number: usize, settings: Settings) -> Self {
        Self {
            number,
            settings,
            state: ComputationState::PreparingBoard,
            run: None,
            preview: None,
        }
    }

    /// Starts computing with the prepared board.
    pub(super) fn launch(&mut self, computation: PreparedComputation, exec: &BackgroundExecutor) {
        let rect = computation.rect();
        let thickness = self.settings.thread_width_px(rect.width, rect.height);
        let threads = self.settings.threads;
        let total = threads as usize;
        let decay = super::prepare::decay_from(self.settings);
        let out_of_memory = || {
            let needed = Canvas::bytes(rect.width, rect.height) + Run::bytes(total);
            ComputationState::Failed(
                t!(
                    "computation.error.memory",
                    needed = memory::format_mib(needed),
                    available = memory::format_mib(memory::available())
                )
                .to_string(),
            )
        };

        let Some(canvas) = Canvas::try_new(rect.width, rect.height) else {
            self.state = out_of_memory();
            return;
        };
        let Some(run) = Run::start(exec, computation, decay, threads) else {
            drop(canvas);
            self.state = out_of_memory();
            return;
        };

        self.run = Some(run);
        self.preview = Some(Preview {
            canvas: Some(canvas),
            thickness,
            drawn: 0,
            image: None,
            painted: None,
        });
        self.state = ComputationState::Running;
    }

    /// Picks up what the driver did since the last tick. Returns whether
    /// anything visible changed.
    fn poll(&mut self, active: bool) -> bool {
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
            if active {
                changed |= preview.update(run);
            }
            // The status is read before the count, so a finished driver has
            // published everything it ever will.
            if status != DriverStatus::Running && preview.drawn >= run.published() {
                preview.canvas = None;
            }
        }
        changed
    }

    /// Whether the run can still change what this tab shows.
    fn needs_polling(&self) -> bool {
        matches!(self.state, ComputationState::Running)
            || self
                .preview
                .as_ref()
                .is_some_and(|preview| preview.canvas.is_some())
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

    /// Stops the computation for good. What was drawn stays.
    fn stop(&mut self) {
        let Some(run) = &mut self.run else {
            return;
        };
        if matches!(
            self.state,
            ComputationState::Running | ComputationState::Paused
        ) {
            run.stop();
            self.state = ComputationState::Stopped;
        }
    }
}

impl Workspace {
    /// Starts the polling task if it is not running.
    pub(super) fn ensure_polling(&mut self, cx: &mut Context<Self>) {
        if self.polling {
            return;
        }
        self.polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                match this.update(cx, |this, cx| this.poll_runs(cx)) {
                    Ok(true) => {}
                    _ => break,
                }
            }
        })
        .detach();
    }

    /// One tick of the polling task. Returns whether it has to go on.
    fn poll_runs(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let mut alive = false;
        for (index, tab) in self.computations.iter_mut().enumerate() {
            changed |= tab.poll(self.active == Some(index));
            alive |= tab.needs_polling();
        }
        if changed {
            cx.notify();
        }
        self.polling = alive;
        alive
    }

    pub(super) fn computation_view(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(tab) = self.computations.get_mut(index) else {
            return div().into_any_element();
        };
        let name = tab.name();
        let image = tab
            .preview
            .as_mut()
            .and_then(|preview| preview.paint(window));
        let Some(image) = image else {
            let message = match &tab.state {
                ComputationState::PreparingBoard => t!("workspace.preparing_board").to_string(),
                ComputationState::Failed(message) => message.clone(),
                _ => t!("workspace.empty").to_string(),
            };
            return ui::empty_state(name, message).into_any_element();
        };

        let (done, total) = tab
            .run
            .as_ref()
            .map_or((0, 0), |run| (run.published(), run.total()));
        let progress = t!(
            "computation.progress",
            done = i18n::format_display_number(done as f64),
            total = i18n::format_display_number(total as f64)
        )
        .to_string();
        let (status, error) = match &tab.state {
            ComputationState::Running => (t!("computation.state.running").to_string(), false),
            ComputationState::Paused => (t!("computation.state.paused").to_string(), false),
            ComputationState::Finished => (t!("computation.state.finished").to_string(), false),
            ComputationState::Stopped => (t!("computation.state.stopped").to_string(), false),
            ComputationState::Failed(message) => (message.clone(), true),
            ComputationState::PreparingBoard => {
                (t!("workspace.preparing_board").to_string(), false)
            }
        };
        let controllable = matches!(
            tab.state,
            ComputationState::Running | ComputationState::Paused
        );
        let pause_label = if matches!(tab.state, ComputationState::Paused) {
            t!("computation.resume")
        } else {
            t!("computation.pause")
        };

        let bar = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().text_color(rgb(ui::TEXT)).child(progress))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if error { ui::ERROR_TEXT } else { ui::MUTED }))
                            .child(status),
                    ),
            )
            .child(
                ui::secondary_button("computation-pause", pause_label, controllable).when(
                    controllable,
                    |button| {
                        button.on_click(cx.listener(move |workspace, _, _, cx| {
                            if let Some(tab) = workspace.computations.get_mut(index) {
                                tab.toggle_pause();
                            }
                            workspace.ensure_polling(cx);
                            cx.notify();
                        }))
                    },
                ),
            )
            .child(
                ui::secondary_button("computation-stop", t!("computation.stop"), controllable)
                    .when(controllable, |button| {
                        button.on_click(cx.listener(move |workspace, _, _, cx| {
                            if let Some(tab) = workspace.computations.get_mut(index) {
                                tab.stop();
                            }
                            workspace.ensure_polling(cx);
                            cx.notify();
                        }))
                    }),
            );

        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(ui::preview_card(
                img(image).size_full().object_fit(ObjectFit::Contain),
                div(),
                false,
            ))
            .child(bar)
            .into_any_element()
    }
}
