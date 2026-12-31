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
//!   pixels. It depends only on the image and the ellipse frame, so no setting
//!   invalidates it.
//! * The computation stage builds the board from the prepared image. It depends
//!   on the nail count, the minimum nail distance and the nail radius.
//!
//! Only one job is processed at a time, once no newer request has arrived for
//! a while. A newer request cancels the previous one through an
//! [`AtomicBool`]; the core checks it while building the board and while
//! resolving the first best line.

use std::ops::{Deref, DerefMut};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
};
use std::time::Duration;

use image::{GenericImageView, Luma, Pixel as _, Rgba, RgbaImage, imageops};
use rust_i18n::t;
use string_art::{
    Board, Cached, Clip, Criterion, Decay, Ellipse, Frac, Marks, Mean, Monochrome,
    SquaredError, SquaredErrorAlpha, Walk,
    computation::ComputationExecutor,
    ellipse,
    geometry::Rect,
    nails::{Anchor, Circular, NailShape, Point},
};
use uom::si::length::millimeter;
use web_time::Instant;

use crate::pool::{Pool, PoolExec};
use crate::guard;
use crate::memory::{self, Lease};
use crate::settings::{SelectionCriterion, Settings};

use super::ellipse::EllipseFrame;
use super::computation::{Computation, LineLegend, NailLegend, Ready, Startable};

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

/// A prepared board, walker, criterion and schedule together with the share of
/// the memory budget they hold. Turning it into a [`RunningComputation`] via
/// [`Self::start`] consumes the prepared state and keeps the leases alive for
/// the duration of the run.
pub struct PreparedComputation {
    startable: Box<dyn Startable>,
    /// What the indices of its lines mean.
    legend: Arc<dyn LineLegend>,
    _lease: Lease<'static>,
    /// Budget share of the line cache, in cached mode.
    _cache_lease: Option<Lease<'static>>,
}

impl PreparedComputation {
    pub fn rect(&self) -> Rect<usize> {
        self.startable.rect()
    }

    pub fn legend(&self) -> &Arc<dyn LineLegend> {
        &self.legend
    }

    /// Starts the computation on a worker thread with the final `decay` and
    /// `threads`.
    pub fn start(self, decay: Decay, threads: u32) -> RunningComputation {
        RunningComputation {
            computation: self.startable.start(decay, threads),
            legend: self.legend,
            _lease: self._lease,
            _cache_lease: self._cache_lease,
        }
    }
}

/// A running computation together with the memory leases inherited from its
/// [`PreparedComputation`].
pub struct RunningComputation {
    computation: Box<dyn Computation>,
    legend: Arc<dyn LineLegend>,
    _lease: Lease<'static>,
    _cache_lease: Option<Lease<'static>>,
}

impl RunningComputation {
    #[allow(dead_code)]
    pub fn legend(&self) -> &Arc<dyn LineLegend> {
        &self.legend
    }
}

impl Deref for RunningComputation {
    type Target = dyn Computation;

    fn deref(&self) -> &Self::Target {
        &*self.computation
    }
}

impl DerefMut for RunningComputation {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut *self.computation
    }
}

/// The cropped and rescaled image, reduced to the weights the computation needs.
pub struct PreparedImage {
    pub width: usize,
    pub height: usize,
    pub weights: Vec<Frac>,
    /// Budget share of `weights`.
    _lease: Lease<'static>,
}

/// What a prepared image depends on: the crop, the resolution and the part of
/// it the thread draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageKey {
    pub frame: EllipseFrame,
    /// Pixels of the prepared image, up to rounding.
    pub pixels: usize,
    pub marks: Marks,
}

pub enum PrepareSource {
    /// Crop and rescale the source image.
    Image { rgba: Arc<RgbaImage>, key: ImageKey },
    /// Reuse the image already prepared for the current frame.
    Cached(Arc<PreparedImage>),
}

pub struct PrepareJob {
    pub key: ImageKey,
    pub image_rev: u64,
    pub settings_rev: u64,
    pub source: PrepareSource,
    pub settings: Settings,
    pub cancel: Arc<AtomicBool>,
}

pub struct Prepared {
    pub key: ImageKey,
    pub image_rev: u64,
    pub settings_rev: u64,
    /// `None` when the image itself could not be prepared; `computation`
    /// then carries the error.
    pub image: Option<Arc<PreparedImage>>,
    pub settings: Settings,
    pub computation: Result<PreparedComputation, PrepareError>,
}

#[derive(Debug, Clone)]
pub enum PrepareError {
    Cancelled,
    Message(String),
}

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

/// Crops `key.frame` out of the source image and rescales it to about
/// `key.pixels` pixels, keeping the aspect of the crop. It may enlarge it.
///
/// The only buffers it allocates are the rescaled grey image (one byte per
/// output pixel, released before returning) and the weights, which are
/// reserved with `try_reserve`. The crop is a view and the rescale reads it
/// pixel by pixel, so nothing proportional to the source size is allocated.
pub fn prepare_image(
    rgba: &RgbaImage,
    key: ImageKey,
) -> Result<PreparedImage, PrepareError> {
    let (x, y, width, height) = crop_rect(key.frame, rgba.width(), rgba.height());
    let (out_width, out_height) = target_size(width, height, key.pixels);
    let pixels = out_width as usize * out_height as usize;

    let peak = pixels.saturating_mul(1 + size_of::<Frac>());
    let mut lease = memory::try_lease(peak).ok_or_else(|| out_of_memory(peak))?;

    // Area average (`thumbnail`) instead of `resize`: it writes straight into
    // the output, without the f32 RGBA intermediate `resize` allocates (up to
    // ~64 MB for a 4096 px crop). It also enlarges, close to a triangle
    // filter (see the tests).
    let cropped = imageops::crop_imm(rgba, x, y, width, height);
    let view = LumaView {
        image: &*cropped,
        board: match key.marks {
            Marks::Dark => u8::MAX,
            Marks::Light => 0,
        },
    };
    let luma = imageops::thumbnail(&view, out_width, out_height);
    let weights = Monochrome::try_weights_from_image(&luma, key.marks)
        .map_err(|_| out_of_memory(peak))?;
    drop(luma);
    lease.shrink_to(weights.len() * size_of::<Frac>());

    Ok(PreparedImage {
        width: out_width as usize,
        height: out_height as usize,
        weights,
        _lease: lease,
    })
}

/// Luma of an RGBA view laid over the board, computed on every read so the
/// rescale can work on the crop without converting it first.
struct LumaView<'a, I> {
    image: &'a I,
    /// Luma of the board, which shows where the image is transparent: the one
    /// that asks for no thread.
    board: u8,
}

impl<I: GenericImageView<Pixel = Rgba<u8>>> GenericImageView for LumaView<'_, I> {
    type Pixel = Luma<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.image.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Luma<u8> {
        let pixel = self.image.get_pixel(x, y);
        let (luma, alpha) = (u32::from(pixel.to_luma()[0]), u32::from(pixel[3]));
        let over = luma * alpha + u32::from(self.board) * (255 - alpha);
        Luma([((over + 127) / 255) as u8])
    }
}

/// Bytes a computation built with `settings` on an image of `pixels` holds:
/// the board, the flag of every drawn segment, its own copy of the weights
/// and, for the squared error, the per-pixel reductions. `None` if the nail
/// settings are invalid.
///
/// The line cache is not included: its size depends on the length of every
/// segment, so it is only known, and leased, once the board is built.
pub fn computation_bytes(settings: &Settings, pixels: usize) -> Option<usize> {
    let maps = match settings.criterion {
        SelectionCriterion::Mean => 1,
        SelectionCriterion::SquaredError => 2,
    };
    let (count, min) = (settings.nail_count, settings.min_nail_distance);
    let (board, segments) = if settings.point_nails() {
        (
            Ellipse::<Point>::estimated_bytes(count, min)?,
            Ellipse::<Point>::segment_count(count, min),
        )
    } else {
        (
            Ellipse::<Circular>::estimated_bytes(count, min)?,
            Ellipse::<Circular>::segment_count(count, min),
        )
    };
    board
        .checked_add(segments.checked_mul(size_of::<bool>())?)?
        .checked_add(pixels.checked_mul(size_of::<Frac>())?.checked_mul(maps)?)
}

/// The error shown when the line cache does not fit in memory.
fn cache_out_of_memory(bytes: usize) -> PrepareError {
    PrepareError::Message(
        t!(
            "prepare.error.cache_memory",
            needed = memory::format_mib(bytes),
            available = memory::format_mib(memory::available())
        )
        .to_string(),
    )
}

/// The error shown when `bytes` do not fit in memory.
fn out_of_memory(bytes: usize) -> PrepareError {
    PrepareError::Message(
        t!(
            "prepare.error.memory",
            needed = memory::format_mib(bytes),
            available = memory::format_mib(memory::available())
        )
        .to_string(),
    )
}

pub fn build_computation(
    image: &PreparedImage,
    settings: Settings,
    exec: PoolExec,
    cancel: &AtomicBool,
) -> Result<PreparedComputation, PrepareError> {
    if settings.point_nails() {
        build_with_nails(image, settings, exec, cancel, Point)
    } else {
        let radius = settings.nail_radius_px(image.width, image.height);
        build_with_nails(image, settings, exec, cancel, Circular(radius))
    }
}

/// Builds the computation on an ellipse of `nails`.
fn build_with_nails<N>(
    image: &PreparedImage,
    settings: Settings,
    exec: PoolExec,
    cancel: &AtomicBool,
    nails: N,
) -> Result<PreparedComputation, PrepareError>
where
    N: NailShape + 'static,
    Ellipse<N>: Send + Sync + 'static,
{
    let width = image.width as f32;
    let height = image.height as f32;

    // The whole computation is leased before anything is allocated. Invalid
    // nail settings have no estimate; `Ellipse` reports them below.
    let bytes = computation_bytes(&settings, image.weights.len()).unwrap_or(0);
    let lease = memory::try_lease(bytes).ok_or_else(|| out_of_memory(bytes))?;

    let ellipse = Ellipse::new_with_cancel(
        Rect::new(height, width),
        nails,
        settings.nail_count,
        settings.min_nail_distance,
        cancel,
    )
    .map_err(|error| match error {
        ellipse::Error::Cancelled => PrepareError::Cancelled,
        ellipse::Error::OutOfMemory { .. } => out_of_memory(bytes),
        error => PrepareError::Message(error.to_string()),
    })?;

    if cancel.load(Ordering::Relaxed) {
        return Err(PrepareError::Cancelled);
    }

    // The computation consumes its weights, so it gets its own copy; the
    // prepared image stays cached for the next build.
    let mut weights = Vec::new();
    weights
        .try_reserve_exact(image.weights.len())
        .map_err(|_| out_of_memory(bytes))?;
    weights.extend_from_slice(&image.weights);

    let rect = Rect::new(image.height, image.width);
    let schedule = Monochrome::new(rect, weights, settings.threads);
    let legend: Arc<dyn LineLegend> = Arc::new(NailLegend::<N>::new(vec![settings.colors.thread()]));

    let mut cache_lease = None;
    let walk = if settings.cached {
        // `estimate` is an upper bound of the cache, known without building it.
        let estimate = Cached::estimate(ellipse.segments());
        let mut lease =
            memory::try_lease(estimate).ok_or_else(|| cache_out_of_memory(estimate))?;
        if cancel.load(Ordering::Relaxed) {
            return Err(PrepareError::Cancelled);
        }
        let walk = Cached::from_segments(ellipse.segments(), rect, estimate)
            .map_err(|error| cache_out_of_memory(error.needed))?;
        lease.shrink_to(walk.bytes());
        cache_lease = Some(lease);
        Some(walk)
    } else {
        None
    };

    let parts = Parts {
        exec,
        board: ellipse,
        schedule,
    };
    let startable = match walk {
        Some(cached) => parts.with_walk(&settings, cached),
        None => parts.with_walk(&settings, Clip::new()),
    };

    Ok(PreparedComputation {
        startable,
        legend,
        _lease: lease,
        _cache_lease: cache_lease,
    })
}

/// Everything a computation needs except the walker and the criterion, which
/// pick its type, together with the nails.
struct Parts<B> {
    exec: PoolExec,
    board: B,
    schedule: Monochrome,
}

impl<B> Parts<B>
where
    B: Board<Anchor = Anchor> + Send + Sync + 'static,
{
    /// Picks the criterion of `settings` for `walk`.
    fn with_walk<W>(self, settings: &Settings, walk: W) -> Box<dyn Startable>
    where
        W: Walk + Send + Sync + 'static,
    {
        match settings.criterion {
            SelectionCriterion::Mean => self.finish(walk, Mean),
            SelectionCriterion::SquaredError if settings.alpha <= 0. => {
                self.finish(walk, SquaredError)
            }
            SelectionCriterion::SquaredError => {
                self.finish(walk, SquaredErrorAlpha::new(f64::from(settings.alpha)))
            }
        }
    }

    fn finish<W, C>(self, walk: W, criterion: C) -> Box<dyn Startable>
    where
        W: Walk + 'static,
        C: Criterion + 'static,
        PoolExec: ComputationExecutor<B, W, C>,
        Ready<B, W, C, Monochrome, PoolExec>: Startable,
    {
        Box::new(Ready {
            exec: self.exec,
            board: self.board,
            walk,
            criterion,
            prepared: self.schedule,
        })
    }
}

/// Decay rule corresponding to `settings`.
/// What each thread wears out: its opacity scales the decay, and goes in here
/// so that changing it does not rebuild the computation.
pub fn decay_from(settings: Settings) -> Decay {
    Decay::Flat(frac(settings.decay)).with_opacity(settings.thread_opacity)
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

/// Size of about `pixels` pixels with the aspect of `width × height`.
fn target_size(width: u32, height: u32, pixels: usize) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    let area = f64::from(width) * f64::from(height);
    let scale = (pixels as f64 / area).sqrt();
    (
        (f64::from(width) * scale).round().max(1.) as u32,
        (f64::from(height) * scale).round().max(1.) as u32,
    )
}

/// The synchronous part of one job: the prepared image (reused or built) and
/// the computation on top of it.
fn run_job(
    source: PrepareSource,
    settings: Settings,
    exec: PoolExec,
    cancel: &AtomicBool,
    _image_rev: u64,
    _settings_rev: u64,
) -> (
    Option<Arc<PreparedImage>>,
    Result<PreparedComputation, PrepareError>,
) {
    let image = match source {
        PrepareSource::Cached(image) => image,
        PrepareSource::Image { rgba, key } => match prepare_image(&rgba, key) {
            Ok(image) => Arc::new(image),
            Err(error) => {
                prep_log!("image failed: image_rev={_image_rev} settings_rev={_settings_rev}");
                return (None, Err(error));
            }
        },
    };

    if cancel.load(Ordering::Relaxed) {
        prep_log!(
            "computation skipped (superseded): image_rev={_image_rev} settings_rev={_settings_rev}"
        );
        return (Some(image), Err(PrepareError::Cancelled));
    }

    prep_log!(
        "computation start/restart: image_rev={} settings_rev={} nails={} min_distance={} radius={:.2}mm threads={} image={}x{}",
        _image_rev,
        _settings_rev,
        settings.nail_count,
        settings.min_nail_distance,
        settings.nail_radius.get::<millimeter>(),
        settings.threads,
        image.width,
        image.height
    );
    let computation = build_computation(&image, settings, exec, cancel);
    (Some(image), computation)
}

/// The error shown when a job hit a bug (a panic) instead of finishing.
fn internal_error() -> PrepareError {
    PrepareError::Message(t!("prepare.error.internal").to_string())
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
        self.running = Some(RunningJob {
            key,
            image_rev,
            settings_rev,
            settings,
            crashed: crashed.clone(),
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
                run_job(source, settings, exec, &cancel, image_rev, settings_rev)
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

    pub fn request_image(
        &mut self,
        rgba: Arc<RgbaImage>,
        key: ImageKey,
        settings: Settings,
    ) {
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
    use super::*;
    use crate::settings::SettingField;
    use crate::units::LengthUnit;
    use uom::si::f32::Length;

    fn test_image() -> Arc<PreparedImage> {
        Arc::new(PreparedImage {
            width: 2,
            height: 2,
            weights: vec![Frac::ZERO; 4],
            _lease: memory::try_lease(4 * size_of::<Frac>()).unwrap(),
        })
    }

    fn test_preparation() -> Preparation {
        Preparation::new(Pool::new())
    }

    /// The job waiting to start.
    fn queued(preparation: &mut Preparation) -> PrepareJob {
        preparation.waiting.take().expect("the job should be queued").0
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
            marks: Marks::Dark,
        }
    }

    fn cache_image(preparation: &mut Preparation, frame: EllipseFrame) {
        preparation.prepared_image = Some(test_image());
        preparation.cached_key = Some(key(frame));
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
    fn target_size_keeps_the_pixels_and_the_aspect() {
        assert_eq!(target_size(2048, 2048, 1 << 20), (1024, 1024));
        assert_eq!(target_size(4096, 1024, 1 << 20), (2048, 512));
        let (width, height) = target_size(3000, 777, 1 << 20);
        assert!((width * height).abs_diff(1_048_576) < 2_048);
        // Enlarging.
        assert_eq!(target_size(100, 50, 2_000_000), (2000, 1000));
        assert_eq!(target_size(64, 256, 4096 * 4096), (2048, 8192));
    }

    #[test]
    fn prepared_image_has_one_weight_per_pixel() {
        let image = RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255]));
        let prepared = prepare_image(&image, key(EllipseFrame::FULL)).unwrap();
        assert_eq!(prepared.width * prepared.height, prepared.weights.len());
        assert!((prepared.width * prepared.height).abs_diff(1_048_576) < 2_048);
    }

    /// A PNG with the background cut out keeps any color under it.
    #[test]
    fn transparent_parts_ask_for_no_thread() {
        let image = RgbaImage::from_fn(64, 64, |x, _| {
            let hidden = if x % 2 == 0 { 0 } else { 255 };
            image::Rgba([hidden, hidden, hidden, 0])
        });
        for marks in [Marks::Dark, Marks::Light] {
            let key = ImageKey {
                marks,
                ..key(EllipseFrame::FULL)
            };
            let prepared = prepare_image(&image, key).unwrap();
            assert!(prepared.weights.iter().all(|&w| w == Frac::ZERO));
        }
    }

    #[test]
    fn the_prepared_image_follows_the_resolution() {
        let image = RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255]));
        for pixels in [2048, 3_000_000] {
            let key = ImageKey {
                frame: EllipseFrame::FULL,
                pixels,
                marks: Marks::Dark,
            };
            let prepared = prepare_image(&image, key).unwrap();
            // The aspect of the crop, up to the rounding of each side.
            assert!(prepared.width.abs_diff(2 * prepared.height) <= 1);
            assert!((prepared.width * prepared.height).abs_diff(pixels) < pixels / 100 + 4);
        }
    }

    #[test]
    fn the_resolution_is_part_of_the_image_key() {
        let mut preparation = test_preparation();
        cache_image(&mut preparation, EllipseFrame::FULL);
        assert!(preparation.has_image_for(key(EllipseFrame::FULL)));
        assert!(!preparation.has_image_for(ImageKey {
            frame: EllipseFrame::FULL,
            pixels: 2 << 20,
            marks: Marks::Dark,
        }));
        assert!(!preparation.has_image_for(ImageKey {
            marks: Marks::Light,
            ..key(EllipseFrame::FULL)
        }));
    }

    /// Reference: the previous pipeline (`resize` with a triangle filter,
    /// then the inverted luma of every pixel).
    fn triangle_weights(rgba: &RgbaImage, width: u32, height: u32) -> Vec<Frac> {
        let resized = imageops::resize(rgba, width, height, imageops::FilterType::Triangle);
        Monochrome::weights_from_image(&resized, Marks::Dark)
    }

    fn mean_abs_diff(a: &[Frac], b: &[Frac]) -> f64 {
        assert_eq!(a.len(), b.len());
        let total: f64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| (a.to_num::<f64>() - b.to_num::<f64>()).abs())
            .sum();
        total / a.len() as f64
    }

    #[test]
    fn a_flat_image_gives_flat_weights() {
        let image = RgbaImage::from_pixel(3000, 1700, image::Rgba([40, 90, 200, 255]));
        let prepared = prepare_image(&image, key(EllipseFrame::FULL)).unwrap();
        let first = prepared.weights[0];
        assert!(prepared.weights.iter().all(|&weight| weight == first));
    }

    #[test]
    fn the_area_average_stays_close_to_the_triangle_filter() {
        // A smooth gradient plus a sharp diagonal edge, downscaled (2048 to
        // 1024) and upscaled (300 to 1024).
        for size in [2048, 300] {
            let image = RgbaImage::from_fn(size, size, |x, y| {
                let ramp = (x * 255 / size) as u8;
                let edge = if x > y { 255 } else { 0 };
                image::Rgba([ramp, edge, ramp / 2 + edge / 2, 255])
            });
            let prepared = prepare_image(&image, key(EllipseFrame::FULL)).unwrap();
            let reference = triangle_weights(&image, prepared.width as u32, prepared.height as u32);
            let diff = mean_abs_diff(&prepared.weights, &reference);
            assert!(diff < 0.01, "size {size}: mean difference {diff}");
        }
    }

    #[test]
    fn computation_bytes_covers_the_board_and_the_weights() {
        const MIB: usize = 1024 * 1024;
        let mut settings = Settings::default();
        let pixels = 1 << 20;
        let default = computation_bytes(&settings, pixels).unwrap();
        assert!((4 * MIB..64 * MIB).contains(&default), "{default}");

        // The worst case of the sliders: about 33.5 M segments of 16 bytes,
        // plus the flag the computation keeps for each one. It is checked
        // against the budget before anything is allocated.
        settings.nail_count = 4096;
        settings.min_nail_distance = 1;
        let worst = computation_bytes(&settings, pixels).unwrap();
        assert!(worst > 512 * MIB, "{worst}");

        settings.min_nail_distance = 4096;
        assert_eq!(computation_bytes(&settings, pixels), None);
    }

    #[test]
    fn point_nails_need_a_quarter_of_the_board() {
        let mut settings = Settings::default();
        let weights = computation_bytes(&Settings::default(), 0).unwrap();
        let circular = computation_bytes(&settings, 0).unwrap();
        settings.nail_radius = Length::default();
        let point = computation_bytes(&settings, 0).unwrap();
        assert!(point < circular);
        assert_eq!(weights, circular);
        // One segment per pair of nails instead of four.
        let nails = settings.nail_count * size_of::<string_art::geometry::Point<f32>>();
        assert_eq!((circular - nails) / 4, point - nails);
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
