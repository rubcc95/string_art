//! Background preparation of the computation for one workspace.
//!
//! The expensive part of starting a computation is building the board: the
//! nails, every segment between them and the first best line of every layer.
//! This module keeps a ready-to-run [`Computation`] for the current image and
//! settings, so pressing Start only has to take it.
//!
//! There are two caches:
//!
//! * The image stage crops the ellipse and rescales it to about 1 048 576
//!   pixels. It depends only on the image and the ellipse frame, and on whether it is read in color, so few settings
//!   invalidate it.
//! * The computation stage builds the board from the prepared image. It depends
//!   on the nail count, the minimum nail distance and the nail radius.
//!
//! Only one job is processed at a time, once no newer request has arrived for
//! a while. A newer request cancels the previous one through an
//! [`AtomicBool`]; the core checks it while building the board and while
//! resolving the first best line.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
};
use std::time::Duration;

use image::RgbaImage;
use uom::si::length::millimeter;
use web_time::Instant;

use crate::guard;
use crate::pool::Pool;
use crate::settings::Settings;

/// Wait after the last request before starting a build.
const PREPARE_DEBOUNCE: Duration = Duration::from_millis(250);

/// Diagnostic trace of the preparation pipeline. Compiled out of release
/// builds.
macro_rules! prep_log {
    ($($arg:tt)*) => {
        #[cfg(debug_assertions)]
        {
            eprintln!("[prepare] {}", format_args!($($arg)*));
        }
    };
}

// After the macro, so that they see it.
pub mod build;
pub mod crop;
mod job;
mod multi;
pub mod progress;

pub use build::PreparedComputation;
pub use crop::{Content, ImageKey, Pixels, prepare_image};
pub use job::Prepared;
pub use progress::Stage;

use crop::PreparedImage;
use job::{PrepareError, PrepareJob, PrepareSource, internal_error, run_job};
use progress::Progress;

/// What the workspace should do with a finished job.
pub enum Applied {
    /// A newer request superseded this result.
    Ignored,
    /// The image is current and cached, but the computation is stale.
    ImageOnly,
    /// Both the image and the computation are current.
    Ready(PreparedComputation),
    /// The current job failed.
    Failed(String),
}

/// Prepares computations in the background, one at a time.
pub struct Preparation {
    pool: Pool,
    /// The last request and when it stops waiting for a newer one.
    waiting: Option<(PrepareJob, Instant)>,
    running: Option<RunningJob>,
    sender: Sender<Prepared>,
    results: Receiver<Prepared>,
    prepared_image: Option<Arc<PreparedImage>>,
    prepared: Option<PreparedComputation>,
    cached_key: Option<ImageKey>,
    requested_key: Option<ImageKey>,
    image_rev: u64,
    settings_rev: u64,
    cancel: Arc<AtomicBool>,
    pending: bool,
    error: Option<String>,
}

/// What is known of the job in progress from outside.
struct RunningJob {
    key: ImageKey,
    image_rev: u64,
    settings_rev: u64,
    settings: Settings,
    /// Raised from the panic hook if the job's thread dies (only possible
    /// with `panic = "abort"`): it will never report back.
    crashed: Arc<AtomicBool>,
    progress: Arc<Progress>,
}

impl Preparation {
    pub fn new(pool: Pool) -> Self {
        let (sender, results) = mpsc::channel();
        Self {
            pool,
            waiting: None,
            running: None,
            sender,
            results,
            prepared_image: None,
            prepared: None,
            cached_key: None,
            requested_key: None,
            image_rev: 0,
            settings_rev: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            pending: false,
            error: None,
        }
    }

    /// Starts the waiting job when its time comes and returns the finished
    /// one, to be handed to [`Self::apply`]. Never blocks.
    pub fn poll(&mut self) -> Option<Prepared> {
        let finished = self.take_finished();
        if self.running.is_none()
            && let Some((job, _)) = self.waiting.take_if(|(_, due)| Instant::now() >= *due)
        {
            self.launch(job);
        }
        finished
    }

    /// When [`Self::poll`] has something to do again, if ever.
    pub fn is_busy(&self) -> bool {
        self.running.is_some() || self.waiting.is_some()
    }

    /// What the last request is waiting for.
    pub fn stage(&self) -> Stage {
        match &self.running {
            // The job in progress is an old one, about to end.
            Some(_) if self.waiting.is_some() => Stage::Waiting,
            Some(running) => running.progress.stage(),
            None => Stage::Waiting,
        }
    }

    /// Gives up the last request. The next one starts from scratch, except for
    /// the image if it was ready.
    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.waiting = None;
        self.pending = false;
    }

    fn take_finished(&mut self) -> Option<Prepared> {
        let running = self.running.as_ref()?;
        let prepared = match self.results.try_recv() {
            Ok(prepared) => prepared,
            // The job is not retried: the same input would likely panic again
            // and take another thread with it.
            Err(_) if running.crashed.load(Ordering::Acquire) => Prepared {
                key: running.key,
                image_rev: running.image_rev,
                settings_rev: running.settings_rev,
                image: None,
                settings: running.settings,
                computation: Err(internal_error()),
            },
            Err(_) => return None,
        };
        self.running = None;
        Some(prepared)
    }

    fn launch(&mut self, job: PrepareJob) {
        let PrepareJob {
            key,
            image_rev,
            settings_rev,
            source,
            settings,
            cancel,
        } = job;
        let crashed = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Progress::default());
        self.running = Some(RunningJob {
            key,
            image_rev,
            settings_rev,
            settings,
            crashed: crashed.clone(),
            progress: progress.clone(),
        });
        let (sender, exec) = (self.sender.clone(), self.pool.executor());
        self.pool.spawn(move || {
            // It may panic (a bug, not a reachable state). With unwind the
            // panic becomes an error for this job. With abort this thread
            // dies here and `crashed` tells `poll`.
            let on_panic = || {
                if cfg!(panic = "abort") {
                    crashed.store(true, Ordering::Release);
                }
            };
            let (image, computation) = guard::guarded(on_panic, || {
                run_job(
                    source,
                    settings,
                    exec,
                    &cancel,
                    &progress,
                    image_rev,
                    settings_rev,
                )
            })
            .unwrap_or_else(|guard::Panicked| (None, Err(internal_error())));
            let _ = sender.send(Prepared {
                key,
                image_rev,
                settings_rev,
                image,
                settings,
                computation,
            });
        });
    }

    pub fn request_image(&mut self, rgba: Arc<RgbaImage>, key: ImageKey, settings: Settings) {
        let frame = key.frame;
        self.image_rev = self.image_rev.wrapping_add(1);
        self.settings_rev = self.settings_rev.wrapping_add(1);
        prep_log!(
            "image {}: frame=({:.4}, {:.4}, {:.4}, {:.4}) pixels={} image_rev={} source={}x{}",
            if self.image_rev == 1 {
                "start"
            } else {
                "restart"
            },
            frame.x,
            frame.y,
            frame.width,
            frame.height,
            key.pixels,
            self.image_rev,
            rgba.width(),
            rgba.height()
        );
        self.requested_key = Some(key);
        self.prepared_image = None;
        self.cached_key = None;
        self.prepared = None;
        self.error = None;
        self.pending = true;

        let cancel = self.begin_job();
        let job = PrepareJob {
            key,
            image_rev: self.image_rev,
            settings_rev: self.settings_rev,
            source: PrepareSource::Image { rgba, key },
            settings,
            cancel,
        };
        self.waiting = Some((job, Instant::now() + PREPARE_DEBOUNCE));
    }

    pub fn request_computation(&mut self, settings: Settings) {
        let (Some(image), Some(key)) = (self.prepared_image.clone(), self.cached_key) else {
            return;
        };

        self.settings_rev = self.settings_rev.wrapping_add(1);
        self.prepared = None;
        self.error = None;
        self.pending = true;

        let cancel = self.begin_job();
        let job = PrepareJob {
            key,
            image_rev: self.image_rev,
            settings_rev: self.settings_rev,
            source: PrepareSource::Cached(image),
            settings,
            cancel,
        };
        self.waiting = Some((job, Instant::now() + PREPARE_DEBOUNCE));
    }

    pub fn apply(&mut self, prepared: Prepared) -> Applied {
        if prepared.image_rev != self.image_rev {
            prep_log!(
                "ignored (stale image): result image_rev={} settings_rev={} | current image_rev={} settings_rev={}",
                prepared.image_rev,
                prepared.settings_rev,
                self.image_rev,
                self.settings_rev
            );
            return Applied::Ignored;
        }

        let _settings = prepared.settings;
        let (_width, _height) = prepared
            .image
            .as_ref()
            .map_or((0, 0), |image| (image.width, image.height));

        if let Some(image) = prepared.image {
            self.prepared_image = Some(image);
            self.cached_key = Some(prepared.key);
        }

        if prepared.settings_rev != self.settings_rev {
            prep_log!(
                "image ready, computation stale: result image_rev={} settings_rev={} | current image_rev={} settings_rev={}",
                prepared.image_rev,
                prepared.settings_rev,
                self.image_rev,
                self.settings_rev
            );
            return Applied::ImageOnly;
        }

        self.pending = false;
        match prepared.computation {
            Ok(computation) => {
                prep_log!(
                    "ready: image_rev={} settings_rev={} frame=({:.4}, {:.4}, {:.4}, {:.4}) image={}x{} nails={} min_distance={} radius={:.2}mm threads={}",
                    prepared.image_rev,
                    prepared.settings_rev,
                    prepared.key.frame.x,
                    prepared.key.frame.y,
                    prepared.key.frame.width,
                    prepared.key.frame.height,
                    _width,
                    _height,
                    _settings.nail_count,
                    _settings.min_nail_distance,
                    _settings.nail_radius.get::<millimeter>(),
                    _settings.threads
                );
                self.prepared = None;
                self.error = None;
                Applied::Ready(computation)
            }
            Err(PrepareError::Cancelled) => {
                prep_log!(
                    "computation cancelled: image_rev={} settings_rev={}",
                    prepared.image_rev,
                    prepared.settings_rev
                );
                Applied::Ignored
            }
            Err(PrepareError::Message(message)) => {
                prep_log!(
                    "failed: image_rev={} settings_rev={} nails={} min_distance={} radius={:.2}mm threads={} error={}",
                    prepared.image_rev,
                    prepared.settings_rev,
                    _settings.nail_count,
                    _settings.min_nail_distance,
                    _settings.nail_radius.get::<millimeter>(),
                    _settings.threads,
                    message
                );
                self.error = Some(message.clone());
                Applied::Failed(message)
            }
        }
    }

    pub fn set_ready(&mut self, computation: PreparedComputation) {
        self.prepared = Some(computation);
        self.pending = false;
        self.error = None;
    }

    pub fn take_ready(&mut self) -> Option<PreparedComputation> {
        self.prepared.take()
    }

    pub fn has_image_for(&self, key: ImageKey) -> bool {
        self.cached_key == Some(key) && self.prepared_image.is_some()
    }

    /// Whether the cached computation belongs to `key`.
    pub fn is_ready_for(&self, key: ImageKey) -> bool {
        self.cached_key == Some(key) && self.prepared.is_some()
    }

    pub fn requested_key(&self) -> Option<ImageKey> {
        self.requested_key
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    #[allow(dead_code)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn begin_job(&mut self) -> Arc<AtomicBool> {
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        cancel
    }
}

#[cfg(test)]
mod tests {
    use string_art::{Frac, Marks};

    use super::*;
    use crate::memory;
    use crate::settings::SettingField;
    use crate::units::LengthUnit;
    use crate::workspace::EllipseFrame;

    fn test_image() -> Arc<PreparedImage> {
        Arc::new(PreparedImage {
            width: 2,
            height: 2,
            pixels: crop::Pixels::Weights(vec![Frac::ZERO; 4]),
            _lease: memory::try_lease(4 * size_of::<Frac>()).unwrap(),
        })
    }

    fn test_preparation() -> Preparation {
        Preparation::new(Pool::new())
    }

    /// The job waiting to start.
    fn queued(preparation: &mut Preparation) -> PrepareJob {
        preparation
            .waiting
            .take()
            .expect("the job should be queued")
            .0
    }

    /// Polls until a job finishes.
    fn finish(preparation: &mut Preparation) -> Prepared {
        let start = Instant::now();
        loop {
            if let Some(prepared) = preparation.poll() {
                return prepared;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn key(frame: EllipseFrame) -> ImageKey {
        ImageKey {
            frame,
            pixels: 1 << 20,
            content: Content::Weights(Marks::Dark),
        }
    }

    fn cache_image(preparation: &mut Preparation, frame: EllipseFrame) {
        preparation.prepared_image = Some(test_image());
        preparation.cached_key = Some(key(frame));
    }

    #[test]
    fn the_resolution_is_part_of_the_image_key() {
        let mut preparation = test_preparation();
        cache_image(&mut preparation, EllipseFrame::FULL);
        assert!(preparation.has_image_for(key(EllipseFrame::FULL)));
        assert!(!preparation.has_image_for(ImageKey {
            frame: EllipseFrame::FULL,
            pixels: 2 << 20,
            content: Content::Weights(Marks::Dark),
        }));
        assert!(!preparation.has_image_for(ImageKey {
            content: Content::Weights(Marks::Light),
            ..key(EllipseFrame::FULL)
        }));
    }

    #[test]
    fn settings_only_request_a_new_computation_not_a_new_image() {
        let mut preparation = test_preparation();
        let frame = EllipseFrame::FULL;
        cache_image(&mut preparation, frame);

        let original_rev = preparation.image_rev;
        let mut settings = Settings::default();
        preparation.request_computation(settings);
        let job = queued(&mut preparation);
        assert!(matches!(job.source, PrepareSource::Cached(_)));
        assert_eq!(job.image_rev, original_rev);

        for field in SettingField::ALL {
            settings.apply(field, field.value(&settings) + 1.);
            preparation.request_computation(settings);
            let job = queued(&mut preparation);
            assert!(
                matches!(job.source, PrepareSource::Cached(_)),
                "{field:?} must keep the prepared image"
            );
        }
    }

    #[test]
    fn changing_the_frame_requests_a_new_image() {
        let mut preparation = test_preparation();
        let rgba = Arc::new(RgbaImage::new(8, 8));
        let first = EllipseFrame::FULL;
        preparation.request_image(rgba.clone(), key(first), Settings::default());
        let job = queued(&mut preparation);
        let first_rev = job.image_rev;
        assert!(matches!(job.source, PrepareSource::Image { .. }));

        let second = EllipseFrame {
            x: 0.5,
            y: 0.5,
            width: 0.5,
            height: 0.5,
        };
        preparation.request_image(rgba, key(second), Settings::default());
        let job = queued(&mut preparation);
        assert!(matches!(job.source, PrepareSource::Image { .. }));
        assert_eq!(job.image_rev, first_rev + 1);
    }

    #[test]
    fn the_worker_builds_a_ready_computation() {
        let mut preparation = test_preparation();

        let mut settings = Settings::default();
        settings.nail_count = 32;
        settings.min_nail_distance = 2;
        settings.nail_radius = LengthUnit::Millimeter.length(0.5);
        settings.threads = 10;

        let image = RgbaImage::from_pixel(64, 64, image::Rgba([255, 255, 255, 255]));
        preparation.request_image(Arc::new(image), key(EllipseFrame::FULL), settings);

        let prepared = finish(&mut preparation);
        let Applied::Ready(computation) = preparation.apply(prepared) else {
            panic!("the worker should produce a ready computation");
        };
        preparation.set_ready(computation);
        assert!(preparation.take_ready().is_some());
    }

    #[test]
    fn rapid_requests_are_coalesced() {
        let mut preparation = test_preparation();

        let mut settings = Settings::default();
        settings.nail_count = 32;
        settings.min_nail_distance = 2;
        settings.nail_radius = LengthUnit::Millimeter.length(0.5);
        settings.threads = 10;

        let image = Arc::new(RgbaImage::from_pixel(
            32,
            32,
            image::Rgba([255, 255, 255, 255]),
        ));
        for _ in 0..50 {
            preparation.request_image(image.clone(), key(EllipseFrame::FULL), settings);
        }

        let prepared = finish(&mut preparation);
        assert_eq!(prepared.image_rev, 50);
        assert_eq!(prepared.settings_rev, 50);
        assert!(prepared.computation.is_ok());
    }

    #[test]
    fn a_new_request_cancels_the_previous_one() {
        let mut preparation = test_preparation();
        preparation.request_image(
            Arc::new(RgbaImage::new(8, 8)),
            key(EllipseFrame::FULL),
            Settings::default(),
        );
        let first = queued(&mut preparation);

        cache_image(&mut preparation, EllipseFrame::FULL);
        preparation.request_computation(Settings::default());
        let _second = queued(&mut preparation);

        assert!(first.cancel.load(Ordering::Relaxed));
    }
}
