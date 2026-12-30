//! Runs a prepared computation in the background and hands its lines to the
//! UI.
//!
//! The driver task owns the computation and pushes every line into an `rtrb`
//! ring sized for the whole run. The UI only *peeks* at it: it reads the
//! published lines without committing, so the head never moves, the producer
//! never sees the ring full and never touches the consumer's index. Each line
//! costs the driver one `Release` store, and it never wakes the UI; the UI
//! polls at its own pace.
//!
//! Pausing is a flag the driver checks once per line (a relaxed load). While
//! paused it awaits the resume channel, so it holds no pool thread. Stopping
//! closes that channel: the driver ends and drops the computation, while the
//! lines drawn so far stay in the ring as the result.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

use crate::guard;
use crate::memory::{self, Lease};
use async_channel::Sender;
use gpui::BackgroundExecutor;
use rtrb::{Consumer, RingBuffer};
use string_art::Decay;

pub(crate) use super::computation::Line;
use super::computation::LineLegend;
use super::prepare::PreparedComputation;

/// What the driver is doing, as far as it can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DriverStatus {
    /// Computing or paused.
    Running,
    /// Every line was computed.
    Finished,
    /// Stopped by the UI. Nothing else will be published.
    Stopped,
    /// A step failed or panicked. The lines published before stay valid.
    Failed,
}

const RUNNING: u8 = 0;
const FINISHED: u8 = 1;
const FAILED: u8 = 2;
const STOPPED: u8 = 3;

/// State shared by the driver and the UI.
struct Control {
    paused: AtomicBool,
    status: AtomicU8,
}

/// The UI side of a running computation.
pub(crate) struct Run {
    control: Arc<Control>,
    /// `None` once stopped: dropping it closes the channel and ends the
    /// driver.
    resume: Option<Sender<()>>,
    lines: Consumer<Line>,
    /// What the indices of the lines mean.
    #[allow(dead_code)] // Read once the result is exported.
    legend: Arc<dyn LineLegend>,
    total: usize,
    _lease: Lease<'static>,
}

impl Run {
    /// Bytes the ring of a computation of `total` lines holds.
    pub(super) fn bytes(total: usize) -> usize {
        total.saturating_mul(size_of::<Line>())
    }

    /// Starts computing on `exec`. `None` if the ring does not fit in the
    /// memory budget.
    pub(crate) fn start(
        exec: &BackgroundExecutor,
        prepared: PreparedComputation,
        decay: Decay,
        threads: u32,
    ) -> Option<Self> {
        let total = threads as usize;
        let legend = prepared.legend().clone();
        let lease = memory::try_lease(Self::bytes(total))?;
        let (mut producer, lines) = RingBuffer::new(total);
        let control = Arc::new(Control {
            paused: AtomicBool::new(false),
            status: AtomicU8::new(RUNNING),
        });
        let (resume, resumed) = async_channel::bounded::<()>(1);

        let driver = control.clone();
        exec.spawn(async move {
            let control = driver;
            let on_panic = || control.status.store(FAILED, Ordering::Release);
            let Ok(mut computation) = guard::guarded(on_panic, || prepared.start(decay, threads))
            else {
                return;
            };
            if computation.is_poisoned() {
                control.status.store(FAILED, Ordering::Release);
                return;
            }
            loop {
                if control.paused.load(Ordering::Relaxed) {
                    // A stale resume left in the channel only causes one more
                    // turn of the loop, which finds the flag still raised.
                    if resumed.recv().await.is_err() {
                        control.status.store(STOPPED, Ordering::Release);
                        return;
                    }
                    continue;
                }

                // With unwind a panic is caught here; with abort this thread
                // dies, but the hook still marks the run as failed.
                let on_panic = || control.status.store(FAILED, Ordering::Release);
                let Ok(step) = guard::guarded(on_panic, || computation.step()) else {
                    return;
                };
                // A batch that panicked on another thread leaves the result
                // of this step (and every later one) untrustworthy.
                if computation.is_poisoned() {
                    control.status.store(FAILED, Ordering::Release);
                    return;
                }

                let status = match step {
                    Some(Ok(line)) => {
                        match producer.push(line) {
                            Ok(()) => continue,
                            // The pipeline yielded more than its length.
                            Err(_) => FAILED,
                        }
                    }
                    Some(Err(_)) => FAILED,
                    None => FINISHED,
                };
                // After the last push: whoever sees the status also sees
                // every line.
                control.status.store(status, Ordering::Release);
                return;
            }
        })
        .detach();

        Some(Self {
            control,
            resume: Some(resume),
            lines,
            legend,
            total,
            _lease: lease,
        })
    }

    /// Lines the computation will produce if it runs to the end.
    pub(crate) fn total(&self) -> usize {
        self.total
    }

    pub(crate) fn status(&self) -> DriverStatus {
        match self.control.status.load(Ordering::Acquire) {
            RUNNING => DriverStatus::Running,
            FINISHED => DriverStatus::Finished,
            STOPPED => DriverStatus::Stopped,
            _ => DriverStatus::Failed,
        }
    }

    /// Lines published so far. One atomic load.
    pub(crate) fn published(&self) -> usize {
        self.lines.slots()
    }

    /// Runs `f` on every line published so far, from the first one.
    ///
    /// Nothing is consumed: the chunk is dropped without a commit.
    pub(crate) fn with_lines<R>(&mut self, f: impl FnOnce(&[Line]) -> R) -> R {
        let published = self.lines.slots();
        match self.lines.read_chunk(published) {
            Ok(chunk) => {
                let (lines, wrapped) = chunk.as_slices();
                // The head never moves and the ring holds the whole run.
                debug_assert!(wrapped.is_empty());
                f(lines)
            }
            Err(_) => f(&[]),
        }
    }

    pub(crate) fn pause(&self) {
        self.control.paused.store(true, Ordering::Relaxed);
    }

    pub(crate) fn resume(&self) {
        let Some(resume) = &self.resume else {
            return;
        };
        self.control.paused.store(false, Ordering::Relaxed);
        // Full means a resume is already pending.
        let _ = resume.try_send(());
    }

    /// Ends the driver after the line in progress and releases the
    /// computation. The lines published stay readable.
    pub(crate) fn stop(&mut self) {
        self.control.paused.store(true, Ordering::Relaxed);
        self.resume = None;
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use gpui::ThreadedDispatcher;
    use image::RgbaImage;

    use super::*;
    use crate::app::settings::{SelectionCriterion, Settings};
    use crate::app::workspace::prepare::{ImageKey, build_computation, prepare_image};
    use crate::exec::GpuiExec;
    use crate::ui::EllipseFrame;
    use crate::units::LengthUnit;

    /// A computation of `threads` lines on a gradient, built off the main
    /// thread as the app does.
    fn computation(exec: &BackgroundExecutor, threads: u32) -> PreparedComputation {
        computation_with(exec, test_settings(threads))
    }

    fn test_settings(threads: u32) -> Settings {
        let mut settings = Settings::default();
        settings.nail_count = 256;
        settings.min_nail_distance = 4;
        settings.nail_radius = LengthUnit::Millimeter.length(0.5);
        settings.threads = threads;
        settings
    }

    fn computation_with(exec: &BackgroundExecutor, settings: Settings) -> PreparedComputation {
        let image = RgbaImage::from_fn(256, 192, |x, y| {
            let value = ((x + y) % 256) as u8;
            image::Rgba([value, value, value, 255])
        });
        let par = GpuiExec::new(exec.clone());
        let (tx, rx) = mpsc::channel();
        exec.spawn(async move {
            let key = ImageKey {
                frame: EllipseFrame::FULL,
                pixels: settings.pixels(),
            };
            let image = prepare_image(&image, key).ok();
            let computation = image.and_then(|image| {
                build_computation(&image, settings, par, &AtomicBool::new(false)).ok()
            });
            let _ = tx.send(computation);
        })
        .detach();
        rx.recv_timeout(Duration::from_secs(30))
            .expect("the build hung")
            .expect("the build failed")
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn executor() -> BackgroundExecutor {
        BackgroundExecutor::new(Arc::new(ThreadedDispatcher::new()))
    }

    #[test]
    fn a_run_publishes_every_line_and_finishes() {
        let exec = executor();
        let settings = test_settings(300);
        let mut run = Run::start(
            &exec,
            computation_with(&exec, settings),
            super::super::prepare::decay_from(settings),
            300,
        )
        .unwrap();
        assert_eq!(run.total(), 300);
        wait_until(|| run.status() != DriverStatus::Running);
        assert_eq!(run.status(), DriverStatus::Finished);
        assert_eq!(run.published(), 300);

        // Peeking does not consume: the lines are there on every read.
        for _ in 0..2 {
            run.with_lines(|lines| {
                assert_eq!(lines.len(), 300);
                assert!(lines.iter().all(|line| {
                    let s = line.segment;
                    [s.start.x, s.start.y, s.end.x, s.end.y]
                        .iter()
                        .all(|v| v.is_finite())
                }));
            });
        }
    }

    #[test]
    fn every_walker_and_criterion_runs_to_the_end() {
        let exec = executor();
        for (cached, radius) in [(false, 0.5), (true, 0.5), (false, 0.), (true, 0.)] {
            for (criterion, alpha) in [
                (SelectionCriterion::Mean, 0.),
                (SelectionCriterion::SquaredError, 0.),
                (SelectionCriterion::SquaredError, 0.5),
            ] {
                let mut settings = test_settings(50);
                settings.nail_count = 64;
                settings.nail_radius = LengthUnit::Millimeter.length(radius);
                settings.cached = cached;
                settings.criterion = criterion;
                settings.alpha = alpha;

                let run = Run::start(
                    &exec,
                    computation_with(&exec, settings),
                    super::super::prepare::decay_from(settings),
                    settings.threads,
                )
                .unwrap();
                wait_until(|| run.status() != DriverStatus::Running);
                assert_eq!(
                    run.status(),
                    DriverStatus::Finished,
                    "cached={cached} radius={radius} {criterion:?} α={alpha}"
                );
                assert_eq!(run.published(), 50);
            }
        }
    }

    #[test]
    fn a_paused_run_publishes_nothing_until_resumed() {
        let exec = executor();
        let settings = test_settings(20_000);
        let run = Run::start(
            &exec,
            computation_with(&exec, settings),
            super::super::prepare::decay_from(settings),
            20_000,
        )
        .unwrap();
        wait_until(|| run.published() > 0);
        run.pause();

        // The line in progress may still land; after that, nothing.
        std::thread::sleep(Duration::from_millis(100));
        let paused_at = run.published();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(run.published(), paused_at);
        assert_eq!(run.status(), DriverStatus::Running);

        run.resume();
        wait_until(|| run.published() > paused_at);
    }

    #[test]
    fn a_stopped_run_ends_and_keeps_its_lines() {
        let exec = executor();
        let settings = test_settings(20_000);
        let mut run = Run::start(
            &exec,
            computation_with(&exec, settings),
            super::super::prepare::decay_from(settings),
            20_000,
        )
        .unwrap();
        wait_until(|| run.published() > 0);
        run.stop();
        wait_until(|| run.status() != DriverStatus::Running);
        assert_eq!(run.status(), DriverStatus::Stopped);

        let stopped_at = run.published();
        assert!(stopped_at > 0 && stopped_at < 20_000);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(run.published(), stopped_at);
        assert_eq!(run.with_lines(|lines| lines.len()), stopped_at);
    }
}
