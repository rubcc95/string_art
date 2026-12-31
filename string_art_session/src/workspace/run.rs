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
//! Pausing is a flag the driver checks once per line. A paused driver leaves
//! its work in a slot and returns its thread to the pool; resuming starts
//! another one with it. Stopping drops the computation, while the lines drawn
//! so far stay in the ring as the result.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};
use std::time::Duration;

use rtrb::{Consumer, Producer, RingBuffer};
use string_art::Decay;
use web_time::Instant;

use crate::guard;
use crate::memory::{self, Lease};
use crate::pool::{Pool, lock};

pub use super::computation::Line;
use super::computation::LineLegend;
use super::prepare::build::{PreparedComputation, RunningComputation};

/// What the driver is doing, as far as it can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverStatus {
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

/// Longest a driver keeps its thread while other tasks wait for one.
const SLICE: Duration = Duration::from_millis(50);

/// What the UI wants the driver to do.
const RUN: u8 = 0;
const PAUSE: u8 = 1;
const STOP: u8 = 2;

/// State shared by the driver and the UI.
struct Control {
    /// Read without the lock by the driver, once per line; written under the
    /// lock of `parked`, so a resume cannot miss a driver about to park.
    order: AtomicU8,
    status: AtomicU8,
    parked: Mutex<Option<Driver>>,
}

/// The computation and the ring it fills.
struct Driver {
    computation: RunningComputation,
    lines: Producer<Line>,
}

impl Driver {
    /// Computes until the end, a pause, a stop or, if other tasks wait for a
    /// thread, the end of the slice.
    fn drive(mut self, pool: &Pool, control: &Arc<Control>) {
        let start = Instant::now();
        loop {
            if control.order.load(Ordering::Relaxed) != RUN {
                let mut parked = lock(&control.parked);
                match control.order.load(Ordering::Relaxed) {
                    RUN => {}
                    PAUSE => {
                        *parked = Some(self);
                        return;
                    }
                    _ => {
                        control.status.store(STOPPED, Ordering::Release);
                        return;
                    }
                }
            }
            if pool.is_contended() && start.elapsed() > SLICE {
                self.launch(pool, control);
                return;
            }
            if let Some(status) = self.step(control) {
                // After the last push: whoever sees the status also sees
                // every line.
                control.status.store(status, Ordering::Release);
                return;
            }
        }
    }

    /// Computes and publishes one line. Returns the final status, if this was
    /// the end.
    fn step(&mut self, control: &Control) -> Option<u8> {
        // With unwind a panic is caught here; with abort this thread dies,
        // but the hook still marks the run as failed.
        let on_panic = || control.status.store(FAILED, Ordering::Release);
        let Ok(step) = guard::guarded(on_panic, || self.computation.step()) else {
            return Some(FAILED);
        };
        // A batch that panicked on another thread leaves the result of this
        // step (and every later one) untrustworthy.
        if self.computation.is_poisoned() {
            return Some(FAILED);
        }
        match step {
            // A full ring means the pipeline yielded more than its length.
            Some(Ok(line)) => self.lines.push(line).is_err().then_some(FAILED),
            Some(Err(_)) => Some(FAILED),
            None => Some(FINISHED),
        }
    }

    fn launch(self, pool: &Pool, control: &Arc<Control>) {
        let (owned, control) = (pool.clone(), control.clone());
        pool.spawn(move || self.drive(&owned, &control));
    }
}

/// The UI side of a running computation.
pub struct Run {
    control: Arc<Control>,
    pool: Pool,
    lines: Consumer<Line>,
    /// What the indices of the lines mean.
    #[allow(dead_code)] // Read once the result is exported.
    legend: Arc<dyn LineLegend>,
    total: usize,
    _lease: Lease<'static>,
}

impl Run {
    /// Bytes the ring of a computation of `total` lines holds.
    pub fn bytes(total: usize) -> usize {
        total.saturating_mul(size_of::<Line>())
    }

    /// Starts computing on `pool`. `None` if the ring does not fit in the
    /// memory budget.
    pub fn start(
        pool: &Pool,
        prepared: PreparedComputation,
        decay: Decay,
        threads: u32,
    ) -> Option<Self> {
        let total = threads as usize;
        let legend = prepared.legend().clone();
        let lease = memory::try_lease(Self::bytes(total))?;
        let (producer, lines) = RingBuffer::new(total);
        let control = Arc::new(Control {
            order: AtomicU8::new(RUN),
            status: AtomicU8::new(RUNNING),
            parked: Mutex::new(None),
        });
        let (owned, worker_control) = (pool.clone(), control.clone());
        pool.spawn(move || {
            let on_panic = || worker_control.status.store(FAILED, Ordering::Release);
            let Ok(computation) = guard::guarded(on_panic, || prepared.start(decay, threads))
            else {
                return;
            };
            if computation.is_poisoned() {
                worker_control.status.store(FAILED, Ordering::Release);
                return;
            }
            let driver = Driver {
                computation,
                lines: producer,
            };
            driver.drive(&owned, &worker_control);
        });

        Some(Self {
            control,
            pool: pool.clone(),
            lines,
            legend,
            total,
            _lease: lease,
        })
    }

    /// Lines the computation will produce if it runs to the end.
    pub fn total(&self) -> usize {
        self.total
    }

    pub fn status(&self) -> DriverStatus {
        match self.control.status.load(Ordering::Acquire) {
            RUNNING => DriverStatus::Running,
            FINISHED => DriverStatus::Finished,
            STOPPED => DriverStatus::Stopped,
            _ => DriverStatus::Failed,
        }
    }

    /// Lines published so far. One atomic load.
    pub fn published(&self) -> usize {
        self.lines.slots()
    }

    /// Runs `f` on every line published so far, from the first one.
    ///
    /// Nothing is consumed: the chunk is dropped without a commit.
    pub fn with_lines<R>(&mut self, f: impl FnOnce(&[Line]) -> R) -> R {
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

    pub fn pause(&self) {
        self.order(PAUSE);
    }

    pub fn resume(&self) {
        if let Some(driver) = self.order(RUN) {
            driver.launch(&self.pool, &self.control);
        }
    }

    /// Ends the driver after the line in progress and releases the
    /// computation. The lines published stay readable.
    pub fn stop(&self) {
        if let Some(driver) = self.order(STOP) {
            self.control.status.store(STOPPED, Ordering::Release);
            // Freeing a board takes a while.
            self.pool.spawn(move || drop(driver));
        }
    }

    /// Gives an order and takes the parked driver, if there is one and the
    /// order is for it.
    fn order(&self, order: u8) -> Option<Driver> {
        let mut parked = lock(&self.control.parked);
        self.control.order.store(order, Ordering::Relaxed);
        if order == PAUSE { None } else { parked.take() }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use image::RgbaImage;

    use super::super::ellipse::EllipseFrame;
    use super::super::prepare::build::{build_computation, decay_from};
    use super::super::prepare::crop::{Content, ImageKey, prepare_image};
    use super::super::prepare::progress::Progress;
    use super::*;
    use crate::settings::{Mode, SelectionCriterion, SettingField, Settings, Tracing};
    use crate::units::LengthUnit;

    fn test_settings(threads: u32) -> Settings {
        let mut settings = Settings::default();
        settings.nail_count = 256;
        settings.min_nail_distance = 4;
        settings.nail_radius = LengthUnit::Millimeter.length(0.5);
        settings.threads = threads;
        settings
    }

    fn computation_with(pool: &Pool, settings: Settings) -> PreparedComputation {
        let image = RgbaImage::from_fn(256, 192, |x, y| {
            let value = ((x + y) % 256) as u8;
            image::Rgba([value, value, value, 255])
        });
        let key = ImageKey {
            frame: EllipseFrame::FULL,
            pixels: settings.pixels(),
            content: Content::of(&settings),
        };
        let image = prepare_image(&image, key).ok().expect("no image");
        let cancel = AtomicBool::new(false);
        build_computation(
            &image,
            settings,
            pool.executor(),
            &cancel,
            &Progress::default(),
        )
        .ok()
        .expect("the build failed")
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn start_test(pool: &Pool, threads: u32) -> Option<Run> {
        let settings = test_settings(threads);
        let computation = computation_with(pool, settings);
        let decay = decay_from(settings, computation.rect());
        Run::start(pool, computation, decay, threads)
    }

    #[test]
    fn a_run_publishes_every_line_and_finishes() {
        let pool = Pool::new();
        let mut run = start_test(&pool, 300).unwrap();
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
        let pool = Pool::new();
        for (cached, radius, tracing) in [
            (false, 0.5, Tracing::Pixel),
            (true, 0.5, Tracing::Pixel),
            (false, 0., Tracing::Pixel),
            (true, 0., Tracing::Pixel),
            (false, 0.5, Tracing::Antialiased),
            (true, 0., Tracing::Antialiased),
        ] {
            for (criterion, alpha) in [
                (SelectionCriterion::Mean, 0.),
                (SelectionCriterion::SquaredError, 0.),
                (SelectionCriterion::SquaredError, 0.5),
            ] {
                let mut settings = test_settings(50);
                settings.nail_count = 64;
                settings.nail_radius = LengthUnit::Millimeter.length(radius);
                settings.cached = cached;
                settings.tracing = tracing;
                settings.criterion = criterion;
                settings.alpha = alpha;

                let computation = computation_with(&pool, settings);
                let decay = decay_from(settings, computation.rect());
                let run = Run::start(&pool, computation, decay, settings.threads).unwrap();
                wait_until(|| run.status() != DriverStatus::Running);
                assert_eq!(
                    run.status(),
                    DriverStatus::Finished,
                    "cached={cached} radius={radius} {tracing:?} {criterion:?} α={alpha}"
                );
                assert_eq!(run.published(), 50);
            }
        }
    }

    #[test]
    fn several_threads_run_with_every_walker_and_criterion() {
        let pool = Pool::new();
        for (cached, criterion, rings, tracing) in [
            (false, SelectionCriterion::Mean, 1, Tracing::Pixel),
            (false, SelectionCriterion::Mean, 1, Tracing::Antialiased),
            (true, SelectionCriterion::Mean, 3, Tracing::Pixel),
            (true, SelectionCriterion::Mean, 3, Tracing::Antialiased),
            (false, SelectionCriterion::SquaredError, 3, Tracing::Pixel),
            (
                false,
                SelectionCriterion::SquaredError,
                3,
                Tracing::Antialiased,
            ),
            (true, SelectionCriterion::SquaredError, 1, Tracing::Pixel),
            (
                true,
                SelectionCriterion::SquaredError,
                1,
                Tracing::Antialiased,
            ),
        ] {
            let mut settings = test_settings(200);
            settings.mode = Mode::Multi;
            settings.apply(SettingField::ResolutionWidth, 128.);
            settings.multi.board = [255, 0, 0];
            settings.multi.rings = rings;
            // One thread thicker than the others.
            settings.apply(SettingField::ThreadWidth, 0.5);
            settings.cached = cached;
            settings.tracing = tracing;
            settings.criterion = criterion;

            let computation = computation_with(&pool, settings);
            let decay = decay_from(settings, computation.rect());
            let mut run = Run::start(&pool, computation, decay, settings.threads).unwrap();
            wait_until(|| run.status() != DriverStatus::Running);
            assert_eq!(run.status(), DriverStatus::Finished);
            assert_eq!(run.published(), 200);
            let palette = settings.palette().len();
            let mut used =
                |color| run.with_lines(|lines| lines.iter().any(|l| usize::from(l.color) == color));
            assert!((0..palette).map(&mut used).filter(|&u| u).count() > 1);
        }
    }

    /// They are applied to a computation that is already prepared.
    #[test]
    fn the_ring_factors_change_the_lines_but_not_the_order_of_the_colors() {
        let pool = Pool::new();
        let lines = |factor: f64| {
            let mut settings = test_settings(200);
            settings.mode = Mode::Multi;
            settings.apply(SettingField::ResolutionWidth, 128.);
            settings.multi.board = [255, 0, 0];
            settings.multi.rings = 4;
            let mut computation = computation_with(&pool, settings);
            for thread in 0..settings.multi.threads().len() {
                for ring in 1..4 {
                    settings.multi.set_ring_factor(thread, ring, factor);
                }
            }
            computation.set_ring_factors(&settings);
            let decay = decay_from(settings, computation.rect());
            let mut run = Run::start(&pool, computation, decay, settings.threads).unwrap();
            wait_until(|| run.status() != DriverStatus::Running);
            assert_eq!(run.status(), DriverStatus::Finished);
            run.with_lines(|lines| {
                let segment = |l: &Line| [l.segment.start.x, l.segment.start.y, l.segment.end.x];
                let colors: Vec<u16> = lines.iter().map(|l| l.color).collect();
                (colors, lines.iter().map(segment).collect::<Vec<_>>())
            })
        };
        let (hidden, whole) = (lines(0.), lines(1.));
        assert_eq!(hidden.0, whole.0);
        assert_ne!(hidden.1, whole.1);
    }

    #[test]
    fn a_paused_run_publishes_nothing_until_resumed() {
        let pool = Pool::new();
        let run = start_test(&pool, 20_000).unwrap();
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
        let pool = Pool::new();
        let mut run = start_test(&pool, 20_000).unwrap();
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

    #[test]
    fn pausing_and_resuming_at_once_never_loses_the_driver() {
        let pool = Pool::new();
        let run = start_test(&pool, 2_000).unwrap();
        while run.status() == DriverStatus::Running {
            run.pause();
            run.resume();
            std::thread::sleep(Duration::from_micros(200));
        }
        assert_eq!(run.status(), DriverStatus::Finished);
        assert_eq!(run.published(), 2_000);
    }

    #[test]
    fn stopping_a_paused_run_stops_it() {
        let pool = Pool::new();
        let run = start_test(&pool, 20_000).unwrap();
        run.pause();
        std::thread::sleep(Duration::from_millis(100));
        run.stop();
        wait_until(|| run.status() == DriverStatus::Stopped);
    }
}
