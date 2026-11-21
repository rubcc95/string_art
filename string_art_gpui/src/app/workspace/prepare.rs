//! Background preparation of the computation for one workspace.
//!
//! The expensive part of starting a computation is building the board: the
//! nails, every segment between them and the first best line of the pipeline.
//! This module keeps a ready-to-run [`Computation`] for the current image and
//! settings, so pressing Start only has to take it.
//!
//! There are two caches:
//!
//! * The image stage crops the ellipse and rescales it to about 1 048 576
//!   pixels. It depends only on the image and the ellipse frame, so no setting
//!   invalidates it.
//! * The computation stage builds the board from the prepared image. It depends
//!   on the nail count, the minimum nail distance and the nail radius.
//!
//! Only one job is processed at a time. A newer request cancels the previous
//! one through [`AtomicBool`]; the core checks it while building the board and
//! while resolving the first best line.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use async_channel::{Sender, TryRecvError};
use gpui::BackgroundExecutor;
use image::{RgbaImage, imageops, imageops::FilterType};
use string_art::{
    Clip, Computation, Decay, Ellipse, Frac, Monocolor,
    board::IntoBoard,
    computation::ComputationError,
    ellipse,
    geometry::Rect,
    nails::{Anchor, Circular, circular::Direction},
};

use crate::exec::GpuiExec;
use crate::ui::EllipseFrame;

use super::super::settings::Settings;

/// The computation works on an image of approximately this many pixels.
const TARGET_EDGE: f64 = 1024.0;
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

pub(crate) type PreparedBoard = <Ellipse<Circular> as IntoBoard>::Board;
pub(crate) type PreparedComputation =
    Computation<PreparedBoard, Monocolor<Anchor<Direction>>, GpuiExec, Clip>;

/// The cropped and rescaled image, reduced to the weights the computation needs.
pub(crate) struct PreparedImage {
    pub width: usize,
    pub height: usize,
    pub weights: Vec<Frac>,
    /// Factor from pixels of the original image to pixels of the prepared one.
    pub radius_scale: f32,
}

pub(crate) enum PrepareSource {
    /// Crop and rescale the source image with this frame.
    Image {
        rgba: Arc<RgbaImage>,
        frame: EllipseFrame,
    },
    /// Reuse the image already prepared for the current frame.
    Cached(Arc<PreparedImage>),
}

pub(crate) struct PrepareJob {
    pub frame: EllipseFrame,
    pub image_rev: u64,
    pub settings_rev: u64,
    pub source: PrepareSource,
    pub settings: Settings,
    pub cancel: Arc<AtomicBool>,
}

pub(crate) struct Prepared {
    pub frame: EllipseFrame,
    pub image_rev: u64,
    pub settings_rev: u64,
    pub image: Arc<PreparedImage>,
    pub settings: Settings,
    pub computation: Result<PreparedComputation, PrepareError>,
}

#[derive(Debug, Clone)]
pub(crate) enum PrepareError {
    Cancelled,
    Message(String),
}

/// What the workspace should do with a finished job.
pub(crate) enum Applied {
    /// A newer request superseded this result.
    Ignored,
    /// The image is current and cached, but the computation is stale.
    ImageOnly,
    /// Both the image and the computation are current.
    Ready(PreparedComputation),
    /// The current job failed.
    Failed(String),
}

/// Crops `frame` out of the source image and rescales it to ~2^20 pixels.
pub(crate) fn prepare_image(rgba: &RgbaImage, frame: EllipseFrame) -> PreparedImage {
    let (x, y, width, height) = crop_rect(frame, rgba.width(), rgba.height());
    let (out_width, out_height) = target_size(width, height);

    let cropped = imageops::crop_imm(rgba, x, y, width, height).to_image();
    let resized = imageops::resize(&cropped, out_width, out_height, FilterType::Triangle);
    let weights = Monocolor::<Anchor<Direction>>::weights_from_image(&resized);

    let scale_x = out_width as f32 / width as f32;
    let scale_y = out_height as f32 / height as f32;

    PreparedImage {
        width: out_width as usize,
        height: out_height as usize,
        weights,
        radius_scale: (scale_x + scale_y) / 2.,
    }
}

pub(crate) fn build_computation(
    image: &PreparedImage,
    settings: Settings,
    exec: GpuiExec,
    cancel: &AtomicBool,
) -> Result<PreparedComputation, PrepareError> {
    let width = image.width as f32;
    let height = image.height as f32;
    let radius = settings.nail_radius_px * image.radius_scale;

    let ellipse = Ellipse::new_with_cancel(
        Rect::new(width, height),
        Circular(radius),
        settings.nail_count,
        settings.min_nail_distance,
        cancel,
    )
    .map_err(|error| match error {
        ellipse::Error::Cancelled => PrepareError::Cancelled,
        error => PrepareError::Message(error.to_string()),
    })?;

    if cancel.load(Ordering::Relaxed) {
        return Err(PrepareError::Cancelled);
    }

    let board = ellipse.into_board(exec.workers());
    let rect = Rect::new(image.width, image.height);
    let monocolor = Monocolor::new(Anchor::default(), image.weights.clone(), settings.threads);
    let walk = Clip::new(rect);
    let decay = Decay::Flat(frac(settings.decay));

    Computation::with_board_with_cancel(exec, monocolor, board, rect, decay, walk, cancel).map_err(
        |error| match error {
            ComputationError::Cancelled => PrepareError::Cancelled,
            ComputationError::Area(error) => PrepareError::Message(error.to_string()),
        },
    )
}

/// Applies the settings that do not need a rebuild of the board.
pub(crate) fn apply_runtime_settings(computation: &mut PreparedComputation, settings: Settings) {
    computation.set_decay(Decay::Flat(frac(settings.decay)));
    computation.pipeline_mut().set_threads(settings.threads);
}

fn frac(value: f32) -> Frac {
    if value >= 1. {
        Frac::MAX
    } else {
        Frac::from_num(value.max(0.))
    }
}

fn crop_rect(frame: EllipseFrame, width: u32, height: u32) -> (u32, u32, u32, u32) {
    let width = width.max(1);
    let height = height.max(1);

    let left = (f64::from(frame.x) * f64::from(width))
        .round()
        .clamp(0., f64::from(width - 1)) as u32;
    let top = (f64::from(frame.y) * f64::from(height))
        .round()
        .clamp(0., f64::from(height - 1)) as u32;
    let right = ((f64::from(frame.x) + f64::from(frame.width)) * f64::from(width))
        .round()
        .clamp(1., f64::from(width)) as u32;
    let bottom = ((f64::from(frame.y) + f64::from(frame.height)) * f64::from(height))
        .round()
        .clamp(1., f64::from(height)) as u32;

    let right = right.max(left + 1).min(width);
    let bottom = bottom.max(top + 1).min(height);
    let left = left.min(right - 1);
    let top = top.min(bottom - 1);

    (left, top, right - left, bottom - top)
}

fn target_size(width: u32, height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    let area = f64::from(width) * f64::from(height);
    let scale = TARGET_EDGE / area.sqrt();
    (
        (f64::from(width) * scale).round().max(1.) as u32,
        (f64::from(height) * scale).round().max(1.) as u32,
    )
}

/// Prepares computations in the background.
pub(crate) struct Preparation {
    jobs: Sender<PrepareJob>,
    prepared_image: Option<Arc<PreparedImage>>,
    prepared: Option<PreparedComputation>,
    cached_frame: Option<EllipseFrame>,
    requested_frame: Option<EllipseFrame>,
    image_rev: u64,
    settings_rev: u64,
    cancel: Arc<AtomicBool>,
    pending: bool,
    error: Option<String>,
}

impl Preparation {
    pub(crate) fn new(exec: BackgroundExecutor, results: Sender<Prepared>) -> Self {
        let (jobs, receiver) = async_channel::unbounded::<PrepareJob>();
        let par = GpuiExec::new(exec.clone());
        exec.clone()
            .spawn(async move {
                while let Ok(mut job) = receiver.recv().await {
                    loop {
                        exec.timer(PREPARE_DEBOUNCE).await;

                        // Drain every request queued during the wait, not just
                        // one: a slider drag can enqueue many and waiting 250 ms
                        // per request would delay the final build by seconds.
                        let mut got_new = false;
                        loop {
                            match receiver.try_recv() {
                                Ok(newer) => {
                                    job = newer;
                                    got_new = true;
                                }
                                Err(TryRecvError::Empty) => break,
                                Err(TryRecvError::Closed) => return,
                            }
                        }

                        if !got_new {
                            break;
                        }
                    }

                    if job.cancel.load(Ordering::Relaxed) {
                        prep_log!(
                            "skipped (superseded): image_rev={} settings_rev={}",
                            job.image_rev,
                            job.settings_rev
                        );
                        continue;
                    }

                    let image = match job.source {
                        PrepareSource::Cached(image) => image,
                        PrepareSource::Image { rgba, frame } => {
                            Arc::new(prepare_image(&rgba, frame))
                        }
                    };

                    let computation = if job.cancel.load(Ordering::Relaxed) {
                        prep_log!(
                            "computation skipped (superseded): image_rev={} settings_rev={}",
                            job.image_rev,
                            job.settings_rev
                        );
                        Err(PrepareError::Cancelled)
                    } else {
                        prep_log!(
                            "computation start/restart: image_rev={} settings_rev={} nails={} min_distance={} radius={:.2} threads={} image={}x{}",
                            job.image_rev,
                            job.settings_rev,
                            job.settings.nail_count,
                            job.settings.min_nail_distance,
                            job.settings.nail_radius_px,
                            job.settings.threads,
                            image.width,
                            image.height
                        );
                        build_computation(&image, job.settings, par.clone(), &job.cancel)
                    };

                    let prepared = Prepared {
                        frame: job.frame,
                        image_rev: job.image_rev,
                        settings_rev: job.settings_rev,
                        image,
                        settings: job.settings,
                        computation,
                    };
                    if results.send(prepared).await.is_err() {
                        return;
                    }
                }
            })
            .detach();

        Self {
            jobs,
            prepared_image: None,
            prepared: None,
            cached_frame: None,
            requested_frame: None,
            image_rev: 0,
            settings_rev: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            pending: false,
            error: None,
        }
    }

    pub(crate) fn request_image(
        &mut self,
        rgba: Arc<RgbaImage>,
        frame: EllipseFrame,
        settings: Settings,
    ) {
        self.image_rev = self.image_rev.wrapping_add(1);
        self.settings_rev = self.settings_rev.wrapping_add(1);
        prep_log!(
            "image {}: frame=({:.4}, {:.4}, {:.4}, {:.4}) image_rev={} source={}x{}",
            if self.image_rev == 1 {
                "start"
            } else {
                "restart"
            },
            frame.x,
            frame.y,
            frame.width,
            frame.height,
            self.image_rev,
            rgba.width(),
            rgba.height()
        );
        self.requested_frame = Some(frame);
        self.prepared_image = None;
        self.cached_frame = None;
        self.prepared = None;
        self.error = None;
        self.pending = true;

        let cancel = self.begin_job();
        let job = PrepareJob {
            frame,
            image_rev: self.image_rev,
            settings_rev: self.settings_rev,
            source: PrepareSource::Image { rgba, frame },
            settings,
            cancel,
        };
        let _ = self.jobs.try_send(job);
    }

    pub(crate) fn request_computation(&mut self, settings: Settings) {
        let (Some(image), Some(frame)) = (self.prepared_image.clone(), self.cached_frame) else {
            return;
        };

        self.settings_rev = self.settings_rev.wrapping_add(1);
        self.prepared = None;
        self.error = None;
        self.pending = true;

        let cancel = self.begin_job();
        let job = PrepareJob {
            frame,
            image_rev: self.image_rev,
            settings_rev: self.settings_rev,
            source: PrepareSource::Cached(image),
            settings,
            cancel,
        };
        let _ = self.jobs.try_send(job);
    }

    pub(crate) fn apply(&mut self, prepared: Prepared) -> Applied {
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
        let _width = prepared.image.width;
        let _height = prepared.image.height;

        self.prepared_image = Some(prepared.image);
        self.cached_frame = Some(prepared.frame);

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
                    "ready: image_rev={} settings_rev={} frame=({:.4}, {:.4}, {:.4}, {:.4}) image={}x{} nails={} min_distance={} radius={:.2} threads={}",
                    prepared.image_rev,
                    prepared.settings_rev,
                    prepared.frame.x,
                    prepared.frame.y,
                    prepared.frame.width,
                    prepared.frame.height,
                    _width,
                    _height,
                    _settings.nail_count,
                    _settings.min_nail_distance,
                    _settings.nail_radius_px,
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
                    "failed: image_rev={} settings_rev={} nails={} min_distance={} radius={:.2} threads={} error={}",
                    prepared.image_rev,
                    prepared.settings_rev,
                    _settings.nail_count,
                    _settings.min_nail_distance,
                    _settings.nail_radius_px,
                    _settings.threads,
                    message
                );
                self.error = Some(message.clone());
                Applied::Failed(message)
            }
        }
    }

    pub(crate) fn set_ready(&mut self, computation: PreparedComputation) {
        self.prepared = Some(computation);
        self.pending = false;
        self.error = None;
    }

    pub(crate) fn take_ready(&mut self) -> Option<PreparedComputation> {
        self.prepared.take()
    }

    pub(crate) fn has_image_for(&self, frame: EllipseFrame) -> bool {
        self.cached_frame == Some(frame) && self.prepared_image.is_some()
    }

    /// Whether the cached computation belongs to `frame`.
    pub(crate) fn is_ready_for(&self, frame: EllipseFrame) -> bool {
        self.cached_frame == Some(frame) && self.prepared.is_some()
    }

    pub(crate) fn requested_frame(&self) -> Option<EllipseFrame> {
        self.requested_frame
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.pending
    }

    #[allow(dead_code)]
    pub(crate) fn error(&self) -> Option<&str> {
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
    use super::*;
    use crate::app::settings::SettingField;
    use async_channel::Receiver;

    fn test_image() -> Arc<PreparedImage> {
        Arc::new(PreparedImage {
            width: 2,
            height: 2,
            weights: vec![Frac::ZERO; 4],
            radius_scale: 1.,
        })
    }

    fn test_preparation() -> (Preparation, Receiver<PrepareJob>) {
        let (jobs, receiver) = async_channel::unbounded();
        (
            Preparation {
                jobs,
                prepared_image: None,
                prepared: None,
                cached_frame: None,
                requested_frame: None,
                image_rev: 0,
                settings_rev: 0,
                cancel: Arc::new(AtomicBool::new(false)),
                pending: false,
                error: None,
            },
            receiver,
        )
    }

    fn cache_image(preparation: &mut Preparation, frame: EllipseFrame) {
        preparation.prepared_image = Some(test_image());
        preparation.cached_frame = Some(frame);
    }

    #[test]
    fn crop_of_the_full_frame_is_the_whole_image() {
        assert_eq!(crop_rect(EllipseFrame::FULL, 100, 50), (0, 0, 100, 50));
    }

    #[test]
    fn crop_uses_the_ellipse_frame() {
        let frame = EllipseFrame {
            x: 0.25,
            y: 0.5,
            width: 0.5,
            height: 0.25,
        };
        assert_eq!(crop_rect(frame, 100, 80), (25, 40, 50, 20));
    }

    #[test]
    fn target_size_keeps_about_one_megapixel() {
        assert_eq!(target_size(2048, 2048), (1024, 1024));
        assert_eq!(target_size(4096, 1024), (2048, 512));
        let (width, height) = target_size(3000, 777);
        assert!((width * height).abs_diff(1_048_576) < 2_048);
    }

    #[test]
    fn prepared_image_has_one_weight_per_pixel() {
        let image = RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255]));
        let prepared = prepare_image(&image, EllipseFrame::FULL);
        assert_eq!(prepared.width * prepared.height, prepared.weights.len());
        assert!((prepared.width * prepared.height).abs_diff(1_048_576) < 2_048);
    }

    #[test]
    fn settings_only_request_a_new_computation_not_a_new_image() {
        let (mut preparation, jobs) = test_preparation();
        let frame = EllipseFrame::FULL;
        cache_image(&mut preparation, frame);

        let original_rev = preparation.image_rev;
        let mut settings = Settings::default();
        preparation.request_computation(settings);
        let job = jobs.try_recv().expect("the job should be queued");
        assert!(matches!(job.source, PrepareSource::Cached(_)));
        assert_eq!(job.image_rev, original_rev);

        for field in SettingField::ALL {
            settings.apply(field, field.value(&settings) + 1.);
            preparation.request_computation(settings);
            let job = jobs.try_recv().expect("the job should be queued");
            assert!(
                matches!(job.source, PrepareSource::Cached(_)),
                "{field:?} must keep the prepared image"
            );
        }
    }

    #[test]
    fn changing_the_frame_requests_a_new_image() {
        let (mut preparation, jobs) = test_preparation();
        let rgba = Arc::new(RgbaImage::new(8, 8));
        let first = EllipseFrame::FULL;
        preparation.request_image(rgba.clone(), first, Settings::default());
        let job = jobs.try_recv().expect("the job should be queued");
        let first_rev = job.image_rev;
        assert!(matches!(job.source, PrepareSource::Image { .. }));

        let second = EllipseFrame {
            x: 0.5,
            y: 0.5,
            width: 0.5,
            height: 0.5,
        };
        preparation.request_image(rgba, second, Settings::default());
        let job = jobs.try_recv().expect("the job should be queued");
        assert!(matches!(job.source, PrepareSource::Image { .. }));
        assert_eq!(job.image_rev, first_rev + 1);
    }

    #[test]
    fn the_worker_builds_a_ready_computation() {
        use gpui::{BackgroundExecutor, ThreadedDispatcher};

        let exec = BackgroundExecutor::new(Arc::new(ThreadedDispatcher::new()));
        let (results_tx, results_rx) = async_channel::unbounded();
        let mut preparation = Preparation::new(exec, results_tx);

        let mut settings = Settings::default();
        settings.nail_count = 32;
        settings.min_nail_distance = 2;
        settings.nail_radius_px = 0.5;
        settings.threads = 10;

        let image = RgbaImage::from_pixel(64, 64, image::Rgba([255, 255, 255, 255]));
        preparation.request_image(Arc::new(image), EllipseFrame::FULL, settings);

        let prepared = results_rx
            .recv_blocking()
            .expect("the worker should send a result");
        let Applied::Ready(computation) = preparation.apply(prepared) else {
            panic!("the worker should produce a ready computation");
        };
        preparation.set_ready(computation);
        assert!(preparation.take_ready().is_some());
    }

    #[test]
    fn rapid_requests_are_coalesced() {
        use gpui::{BackgroundExecutor, ThreadedDispatcher};
        use std::sync::mpsc;
        use std::time::Duration;

        let exec = BackgroundExecutor::new(Arc::new(ThreadedDispatcher::new()));
        let (results_tx, results_rx) = async_channel::unbounded();
        let mut preparation = Preparation::new(exec, results_tx);

        let mut settings = Settings::default();
        settings.nail_count = 32;
        settings.min_nail_distance = 2;
        settings.nail_radius_px = 0.5;
        settings.threads = 10;

        let image = Arc::new(RgbaImage::from_pixel(
            32,
            32,
            image::Rgba([255, 255, 255, 255]),
        ));
        for _ in 0..50 {
            preparation.request_image(image.clone(), EllipseFrame::FULL, settings);
        }

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(prepared) = results_rx.recv_blocking() {
                let _ = tx.send(prepared);
            }
        });

        let prepared = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the worker should coalesce the queued requests");
        assert_eq!(prepared.image_rev, 50);
        assert_eq!(prepared.settings_rev, 50);
        assert!(prepared.computation.is_ok());
    }

    #[test]
    fn a_new_request_cancels_the_previous_one() {
        let (mut preparation, jobs) = test_preparation();
        preparation.request_image(
            Arc::new(RgbaImage::new(8, 8)),
            EllipseFrame::FULL,
            Settings::default(),
        );
        let first = jobs.try_recv().expect("the job should be queued");

        cache_image(&mut preparation, EllipseFrame::FULL);
        preparation.request_computation(Settings::default());
        let _second = jobs.try_recv().expect("the job should be queued");

        assert!(first.cancel.load(Ordering::Relaxed));
    }
}
