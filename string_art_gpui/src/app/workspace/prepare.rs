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

use std::ops::{Deref, DerefMut};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use async_channel::{Sender, TryRecvError};
use gpui::BackgroundExecutor;
use image::{GenericImageView, Luma, Pixel as _, Rgba, RgbaImage, imageops};
use rust_i18n::t;
use string_art::{
    Cached, Clip, Color, Decay, Ellipse, Frac, Mean, Monocolor, PixelWalk, SquaredError,
    SquaredErrorAlpha,
    board::IntoBoard,
    computation::{ComputationError, ComputationExecutor, Pipeline},
    criterion::Criterion,
    ellipse,
    geometry::Rect,
    nails::{self, Anchor, Circular, Point, circular::Direction},
};

use crate::exec::GpuiExec;
use crate::guard;
use crate::memory::{self, Lease};
use crate::ui::EllipseFrame;

use super::super::settings::{SelectionCriterion, Settings};
use super::computation::{Computation, LineLegend, NailLegend, Pipe};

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

/// The board of an ellipse of `N` nails.
type BoardOf<N> = <Ellipse<N> as IntoBoard>::Board;

/// A ready-to-run computation together with the share of the memory budget its
/// board, weights and line cache hold. The leases are returned when the
/// computation is dropped.
pub(crate) struct PreparedComputation {
    computation: Box<dyn Computation>,
    /// What the indices of its lines mean.
    legend: Arc<dyn LineLegend>,
    /// Factor from pixels of the original image to computation pixels.
    image_scale: f32,
    _lease: Lease<'static>,
    /// Budget share of the line cache, in cached mode.
    _cache_lease: Option<Lease<'static>>,
}

impl PreparedComputation {
    pub(crate) fn image_scale(&self) -> f32 {
        self.image_scale
    }

    pub(crate) fn legend(&self) -> &Arc<dyn LineLegend> {
        &self.legend
    }
}

impl Deref for PreparedComputation {
    type Target = dyn Computation;

    fn deref(&self) -> &Self::Target {
        &*self.computation
    }
}

impl DerefMut for PreparedComputation {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut *self.computation
    }
}

/// The cropped and rescaled image, reduced to the weights the computation needs.
pub(crate) struct PreparedImage {
    pub width: usize,
    pub height: usize,
    pub weights: Vec<Frac>,
    /// Factor from pixels of the original image to pixels of the prepared one.
    pub radius_scale: f32,
    /// Budget share of `weights`.
    _lease: Lease<'static>,
}

/// What a prepared image depends on: the crop and the resolution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ImageKey {
    pub frame: EllipseFrame,
    /// Pixels of the prepared image, up to rounding.
    pub pixels: usize,
}

pub(crate) enum PrepareSource {
    /// Crop and rescale the source image.
    Image { rgba: Arc<RgbaImage>, key: ImageKey },
    /// Reuse the image already prepared for the current frame.
    Cached(Arc<PreparedImage>),
}

pub(crate) struct PrepareJob {
    pub key: ImageKey,
    pub image_rev: u64,
    pub settings_rev: u64,
    pub source: PrepareSource,
    pub settings: Settings,
    pub cancel: Arc<AtomicBool>,
}

pub(crate) struct Prepared {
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

/// Crops `key.frame` out of the source image and rescales it to about
/// `key.pixels` pixels, keeping the aspect of the crop. It may enlarge it.
///
/// The only buffers it allocates are the rescaled grey image (one byte per
/// output pixel, released before returning) and the weights, which are
/// reserved with `try_reserve`. The crop is a view and the rescale reads it
/// pixel by pixel, so nothing proportional to the source size is allocated.
pub(crate) fn prepare_image(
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
    let luma = imageops::thumbnail(&LumaView(&*cropped), out_width, out_height);
    let weights = Monocolor::<Anchor<Direction>>::try_weights_from_image(&luma)
        .map_err(|_| out_of_memory(peak))?;
    drop(luma);
    lease.shrink_to(weights.len() * size_of::<Frac>());

    let scale_x = out_width as f32 / width as f32;
    let scale_y = out_height as f32 / height as f32;

    Ok(PreparedImage {
        width: out_width as usize,
        height: out_height as usize,
        weights,
        radius_scale: (scale_x + scale_y) / 2.,
        _lease: lease,
    })
}

/// Luma of an RGBA view, computed on every read so the rescale can work on the
/// crop without converting it first.
struct LumaView<'a, I>(&'a I);

impl<I: GenericImageView<Pixel = Rgba<u8>>> GenericImageView for LumaView<'_, I> {
    type Pixel = Luma<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Luma<u8> {
        self.0.get_pixel(x, y).to_luma()
    }
}

/// Bytes a computation built with `settings` on an image of `pixels` holds:
/// the board, its own copy of the weights and, for the squared error, the
/// per-pixel reductions. `None` if the nail settings are invalid.
///
/// The line cache is not included: its size depends on the length of every
/// segment, so it is only known, and leased, once the board is built.
pub(crate) fn computation_bytes(settings: &Settings, pixels: usize) -> Option<usize> {
    let maps = match settings.criterion {
        SelectionCriterion::Mean => 1,
        SelectionCriterion::SquaredError => 2,
    };
    let (count, min) = (settings.nail_count, settings.min_nail_distance);
    let board = if uses_point_nails(settings) {
        Ellipse::<Point>::estimated_bytes(count, min)?
    } else {
        Ellipse::<Circular>::estimated_bytes(count, min)?
    };
    board.checked_add(pixels.checked_mul(size_of::<Frac>())?.checked_mul(maps)?)
}

/// A radius of zero builds point nails: one straight segment per pair of
/// nails instead of the four tangents of circular ones.
fn uses_point_nails(settings: &Settings) -> bool {
    settings.nail_radius_px <= 0.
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

pub(crate) fn build_computation(
    image: &PreparedImage,
    settings: Settings,
    exec: GpuiExec,
    cancel: &AtomicBool,
) -> Result<PreparedComputation, PrepareError> {
    if uses_point_nails(&settings) {
        build_with_nails(image, settings, exec, cancel, Point)
    } else {
        let radius = settings.nail_radius_px * image.radius_scale;
        build_with_nails(image, settings, exec, cancel, Circular(radius))
    }
}

/// Builds the computation on an ellipse of `nails`.
fn build_with_nails<N>(
    image: &PreparedImage,
    settings: Settings,
    exec: GpuiExec,
    cancel: &AtomicBool,
    nails: N,
) -> Result<PreparedComputation, PrepareError>
where
    N: nails::Builder + 'static,
    N::Link: std::fmt::Display + Into<usize> + Send + Sync + 'static,
    BoardOf<N>: Send + Sync + 'static,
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

    let board = ellipse.into_board(exec.workers());
    let rect = Rect::new(image.height, image.width);
    let pipeline: Pipe<N::Link> = Monocolor::new(Anchor::default(), weights, settings.threads);
    let colors = pipeline
        .color_maps()
        .iter()
        .map(|map| [map.color.r(), map.color.g(), map.color.b()])
        .collect();
    let legend: Arc<dyn LineLegend> = Arc::new(NailLegend::<N>::new(colors));
    let parts = Parts {
        exec,
        pipeline,
        board,
        rect,
        decay: Decay::Flat(frac(settings.decay)),
        cancel,
    };

    let (computation, cache_lease) = if settings.cached {
        // `estimate` is an upper bound of the cache, known without building it.
        let estimate = Cached::estimate(&parts.board);
        let mut cache_lease =
            memory::try_lease(estimate).ok_or_else(|| cache_out_of_memory(estimate))?;
        if cancel.load(Ordering::Relaxed) {
            return Err(PrepareError::Cancelled);
        }
        let walk = Cached::from_board(&parts.board, rect, estimate)
            .map_err(|error| cache_out_of_memory(error.needed))?;
        cache_lease.shrink_to(walk.bytes());
        (parts.with_walk(walk, &settings)?, Some(cache_lease))
    } else {
        (parts.with_walk(Clip::new(rect), &settings)?, None)
    };

    // With abort, a batch that panicked on another thread does not reach
    // this one: the executor is poisoned and the first line is garbage.
    if computation.is_poisoned() {
        return Err(internal_error());
    }

    Ok(PreparedComputation {
        computation,
        legend,
        image_scale: image.radius_scale,
        _lease: lease,
        _cache_lease: cache_lease,
    })
}

/// Everything a computation needs except the walker and the criterion, which
/// pick its type, together with the nails.
struct Parts<'a, B, L> {
    exec: GpuiExec,
    pipeline: Pipe<L>,
    board: B,
    rect: Rect<usize>,
    decay: Decay,
    cancel: &'a AtomicBool,
}

impl<B, L> Parts<'_, B, L>
where
    B: string_art::Board<Anchor = Anchor<L>> + Send + Sync + 'static,
    L: Clone + Default + Into<usize> + Send + Sync + 'static,
{
    /// Picks the criterion of `settings` for `walk`.
    fn with_walk<W>(
        self,
        walk: W,
        settings: &Settings,
    ) -> Result<Box<dyn Computation>, PrepareError>
    where
        W: PixelWalk + Send + Sync + 'static,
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

    fn finish<W, C>(self, walk: W, criterion: C) -> Result<Box<dyn Computation>, PrepareError>
    where
        W: PixelWalk + 'static,
        C: Criterion + 'static,
        GpuiExec: ComputationExecutor<B, Pipe<L>, W, C>,
        string_art::Computation<B, Pipe<L>, GpuiExec, W, C>: Computation,
    {
        let computation = string_art::Computation::with_criterion_with_cancel(
            self.exec,
            self.pipeline,
            self.board,
            self.rect,
            self.decay,
            walk,
            criterion,
            self.cancel,
        )
        .map_err(|error| match error {
            ComputationError::Cancelled => PrepareError::Cancelled,
            ComputationError::Area(error) => PrepareError::Message(error.to_string()),
        })?;
        Ok(Box::new(computation))
    }
}

/// Applies the settings that do not need a rebuild of the board.
pub(crate) fn apply_runtime_settings(computation: &mut PreparedComputation, settings: Settings) {
    computation.set_decay(Decay::Flat(frac(settings.decay)));
    computation.set_threads(settings.threads);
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
    par: &GpuiExec,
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
        "computation start/restart: image_rev={} settings_rev={} nails={} min_distance={} radius={:.2} threads={} image={}x{}",
        _image_rev,
        _settings_rev,
        settings.nail_count,
        settings.min_nail_distance,
        settings.nail_radius_px,
        settings.threads,
        image.width,
        image.height
    );
    // A fresh executor per computation: a panic poisons only this one.
    let computation = build_computation(&image, settings, par.fresh(), cancel);
    (Some(image), computation)
}

/// The error shown when a job hit a bug (a panic) instead of finishing.
fn internal_error() -> PrepareError {
    PrepareError::Message(t!("prepare.error.internal").to_string())
}

/// Prepares computations in the background.
pub(crate) struct Preparation {
    jobs: Sender<PrepareJob>,
    prepared_image: Option<Arc<PreparedImage>>,
    prepared: Option<PreparedComputation>,
    cached_key: Option<ImageKey>,
    requested_key: Option<ImageKey>,
    image_rev: u64,
    settings_rev: u64,
    cancel: Arc<AtomicBool>,
    pending: bool,
    error: Option<String>,
    /// Raised from the panic hook if the loop's thread dies.
    #[cfg_attr(panic = "unwind", allow(dead_code))]
    crashed: Arc<AtomicBool>,
}

impl Preparation {
    pub(crate) fn new(exec: BackgroundExecutor, results: Sender<Prepared>) -> Self {
        let (jobs, receiver) = async_channel::unbounded::<PrepareJob>();
        let par = GpuiExec::new(exec.clone());
        let crashed = Arc::new(AtomicBool::new(false));
        let loop_crashed = crashed.clone();
        exec.clone()
            .spawn(async move {
                let crashed = loop_crashed;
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

                    let PrepareJob {
                        key,
                        image_rev,
                        settings_rev,
                        source,
                        settings,
                        cancel,
                    } = job;

                    // Everything below is synchronous and may panic (a bug,
                    // not a reachable state). With unwind the panic becomes an
                    // error for this job and the loop goes on. With abort this
                    // thread dies here: `crashed` lets the workspace notice and
                    // start a new loop instead of waiting for this one.
                    let on_panic = || {
                        if cfg!(panic = "abort") {
                            crashed.store(true, Ordering::Release);
                        }
                    };
                    let (image, computation) = guard::guarded(on_panic, || {
                        run_job(source, settings, &par, &cancel, image_rev, settings_rev)
                    })
                    .unwrap_or_else(|guard::Panicked| (None, Err(internal_error())));

                    let prepared = Prepared {
                        key,
                        image_rev,
                        settings_rev,
                        image,
                        settings,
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
            cached_key: None,
            requested_key: None,
            image_rev: 0,
            settings_rev: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            pending: false,
            error: None,
            crashed,
        }
    }

    /// Whether the thread running the preparation loop died (only possible
    /// with `panic = "abort"`). The loop is gone: the owner has to replace
    /// this preparation.
    #[cfg_attr(panic = "unwind", allow(dead_code))]
    pub(crate) fn crashed(&self) -> bool {
        self.crashed.load(Ordering::Acquire)
    }

    /// Marks the current request as failed without a job, after the loop was
    /// lost.
    #[cfg_attr(panic = "unwind", allow(dead_code))]
    pub(crate) fn fail(&mut self, message: String) {
        self.pending = false;
        self.prepared = None;
        self.error = Some(message);
    }

    pub(crate) fn request_image(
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
        let _ = self.jobs.try_send(job);
    }

    pub(crate) fn request_computation(&mut self, settings: Settings) {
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
                    "ready: image_rev={} settings_rev={} frame=({:.4}, {:.4}, {:.4}, {:.4}) image={}x{} nails={} min_distance={} radius={:.2} threads={}",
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

    pub(crate) fn has_image_for(&self, key: ImageKey) -> bool {
        self.cached_key == Some(key) && self.prepared_image.is_some()
    }

    /// Whether the cached computation belongs to `key`.
    pub(crate) fn is_ready_for(&self, key: ImageKey) -> bool {
        self.cached_key == Some(key) && self.prepared.is_some()
    }

    pub(crate) fn requested_key(&self) -> Option<ImageKey> {
        self.requested_key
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
            _lease: memory::try_lease(4 * size_of::<Frac>()).unwrap(),
        })
    }

    fn test_preparation() -> (Preparation, Receiver<PrepareJob>) {
        let (jobs, receiver) = async_channel::unbounded();
        (
            Preparation {
                jobs,
                prepared_image: None,
                prepared: None,
                cached_key: None,
                requested_key: None,
                image_rev: 0,
                settings_rev: 0,
                cancel: Arc::new(AtomicBool::new(false)),
                pending: false,
                error: None,
                crashed: Arc::new(AtomicBool::new(false)),
            },
            receiver,
        )
    }

    fn key(frame: EllipseFrame) -> ImageKey {
        ImageKey {
            frame,
            pixels: 1 << 20,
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

    #[test]
    fn the_prepared_image_follows_the_resolution() {
        let image = RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255]));
        for pixels in [2048, 3_000_000] {
            let key = ImageKey {
                frame: EllipseFrame::FULL,
                pixels,
            };
            let prepared = prepare_image(&image, key).unwrap();
            // The aspect of the crop, up to the rounding of each side.
            assert!(prepared.width.abs_diff(2 * prepared.height) <= 1);
            assert!((prepared.width * prepared.height).abs_diff(pixels) < pixels / 100 + 4);
        }
    }

    #[test]
    fn the_resolution_is_part_of_the_image_key() {
        let (mut preparation, _jobs) = test_preparation();
        cache_image(&mut preparation, EllipseFrame::FULL);
        assert!(preparation.has_image_for(key(EllipseFrame::FULL)));
        assert!(!preparation.has_image_for(ImageKey {
            frame: EllipseFrame::FULL,
            pixels: 2 << 20,
        }));
    }

    /// Reference: the previous pipeline (`resize` with a triangle filter,
    /// then the inverted luma of every pixel).
    fn triangle_weights(rgba: &RgbaImage, width: u32, height: u32) -> Vec<Frac> {
        let resized = imageops::resize(rgba, width, height, imageops::FilterType::Triangle);
        Monocolor::<Anchor<Direction>>::weights_from_image(&resized)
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

        // The worst case of the sliders does not fit in the wasm budget, so
        // it is rejected there before anything is allocated.
        settings.nail_count = 4096;
        settings.min_nail_distance = 1;
        let worst = computation_bytes(&settings, pixels).unwrap();
        assert!(worst > 640 * MIB, "{worst}");

        settings.min_nail_distance = 4096;
        assert_eq!(computation_bytes(&settings, pixels), None);
    }

    #[test]
    fn point_nails_need_a_quarter_of_the_board() {
        let mut settings = Settings::default();
        let weights = computation_bytes(&Settings::default(), 0).unwrap();
        let circular = computation_bytes(&settings, 0).unwrap();
        settings.nail_radius_px = 0.;
        let point = computation_bytes(&settings, 0).unwrap();
        assert!(point < circular);
        assert_eq!(weights, circular);
        // One segment per pair of nails instead of four.
        let nails = settings.nail_count * size_of::<string_art::geometry::Point<f32>>();
        assert_eq!((circular - nails) / 4, point - nails);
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
        preparation.request_image(rgba.clone(), key(first), Settings::default());
        let job = jobs.try_recv().expect("the job should be queued");
        let first_rev = job.image_rev;
        assert!(matches!(job.source, PrepareSource::Image { .. }));

        let second = EllipseFrame {
            x: 0.5,
            y: 0.5,
            width: 0.5,
            height: 0.5,
        };
        preparation.request_image(rgba, key(second), Settings::default());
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
        preparation.request_image(Arc::new(image), key(EllipseFrame::FULL), settings);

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
            preparation.request_image(image.clone(), key(EllipseFrame::FULL), settings);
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
            key(EllipseFrame::FULL),
            Settings::default(),
        );
        let first = jobs.try_recv().expect("the job should be queued");

        cache_image(&mut preparation, EllipseFrame::FULL);
        preparation.request_computation(Settings::default());
        let _second = jobs.try_recv().expect("the job should be queued");

        assert!(first.cancel.load(Ordering::Relaxed));
    }
}
