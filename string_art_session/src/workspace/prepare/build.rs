//! From the prepared image to a computation ready to run.

use std::ops::{Deref, DerefMut};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use rust_i18n::t;
use string_art::{
    Board, Cached, Clip, Criterion, Decay, Ellipse, Frac, Mean, Monochrome, Schedule, SquaredError,
    SquaredErrorAlpha, Walk,
    computation::ComputationExecutor,
    ellipse,
    geometry::Rect,
    multicolor::dither,
    nails::{Circular, NailShape, Point},
    walk::{Line, Raster, Strip},
};

use crate::memory::{self, Lease};
use crate::pool::PoolExec;
use crate::settings::{Mode, SelectionCriterion, Settings, Tracing};

use super::super::computation::{
    Computation, IntoSchedule, LineLegend, NailLegend, Ready, Startable,
};
use super::crop::{Pixels, PreparedImage};
use super::job::{PrepareError, internal_error, out_of_memory};
use super::multi::multicolor;
use super::progress::{Progress, Stage};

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

    /// Applies the factors of the rings of `settings`, with the palette it
    /// was prepared with.
    pub fn set_ring_factors(&mut self, settings: &Settings) {
        let palette = settings.palette();
        self.startable.set_ring_factors(&|layer, ring| {
            let factors = palette.get(layer).map(|thread| thread.ring_factors);
            factors.and_then(|f| f.get(ring).copied()).unwrap_or(1.)
        });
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

/// Bytes a computation built with `settings` on an image of `pixels` holds:
/// the board, the flag of every drawn segment, its own copy of the weights
/// and, for the squared error, the per-pixel reductions, both once per color.
/// `None` if the nail settings are invalid.
///
/// The line cache is not included: its size depends on the length of every
/// segment, so it is only known, and leased, once the board is built.
pub fn computation_bytes(settings: &Settings, pixels: usize) -> Option<usize> {
    let maps = match settings.criterion {
        SelectionCriterion::Mean => 1,
        SelectionCriterion::SquaredError => 2,
    };
    // Several threads also take, while they are prepared, the weights of the
    // board and a byte per pixel for its color and another for its ring.
    let (maps, extra) = match settings.mode {
        Mode::Mono => (maps, 0),
        Mode::Multi => (maps * settings.multi.threads().len() + 1, 2),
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
        .checked_add(pixels.checked_mul(size_of::<Frac>().checked_mul(maps)? + extra)?)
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

pub fn build_computation(
    image: &PreparedImage,
    settings: Settings,
    exec: PoolExec,
    cancel: &AtomicBool,
    progress: &Progress,
) -> Result<PreparedComputation, PrepareError> {
    if settings.point_nails() {
        build_with_nails(image, settings, exec, cancel, progress, Point)
    } else {
        let radius = settings.nail_radius_px(image.width, image.height);
        build_with_nails(image, settings, exec, cancel, progress, Circular(radius))
    }
}

/// Builds the computation on an ellipse of `nails`.
fn build_with_nails<N>(
    image: &PreparedImage,
    settings: Settings,
    exec: PoolExec,
    cancel: &AtomicBool,
    progress: &Progress,
    nails: N,
) -> Result<PreparedComputation, PrepareError>
where
    N: NailShape<Nail: Sync, Error: Send> + Sync + 'static,
    Ellipse<N>: Send + Sync + 'static,
{
    let width = image.width as f32;
    let height = image.height as f32;

    // The whole computation is leased before anything is allocated. Invalid
    // nail settings have no estimate; `Ellipse` reports them below.
    let bytes = computation_bytes(&settings, image.width * image.height).unwrap_or(0);
    let lease = memory::try_lease(bytes).ok_or_else(|| out_of_memory(bytes))?;

    progress.enter(Stage::Board);
    let ellipse = Ellipse::new_with_exec(
        &exec,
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

    let workers = exec.clone();
    if cancel.load(Ordering::Relaxed) {
        return Err(PrepareError::Cancelled);
    }

    let rect = Rect::new(image.height, image.width);
    let colors = settings.palette().iter().map(|t| t.color).collect();
    let legend: Arc<dyn LineLegend> = Arc::new(NailLegend::<N>::new(colors));

    let (startable, cache_lease) = match &image.pixels {
        Pixels::Weights(source) => {
            // The computation consumes its weights, so it gets its own copy;
            // the prepared image stays cached for the next build.
            let mut weights = Vec::new();
            weights
                .try_reserve_exact(source.len())
                .map_err(|_| out_of_memory(bytes))?;
            weights.extend_from_slice(source);
            let mut schedule = Monochrome::new(rect, weights, settings.threads);
            if settings.tracing == Tracing::Antialiased {
                schedule = schedule.with_width(widest_px(&settings, rect));
            }
            let parts = Parts {
                exec,
                board: ellipse,
                schedule,
            };
            parts.walk(&settings, rect, cancel, progress)?
        }
        Pixels::Colors(source) => {
            progress.enter(Stage::Colors);
            let schedule = multicolor(&exec, source, &ellipse, &settings, cancel).map_err(
                |error| match error {
                    dither::Error::Cancelled => PrepareError::Cancelled,
                    error => PrepareError::Message(error.to_string()),
                },
            )?;
            let parts = Parts {
                exec,
                board: ellipse,
                schedule,
            };
            parts.walk(&settings, rect, cancel, progress)?
        }
    };

    // A panic on another thread may have left holes in the board or the weights.
    if workers.is_poisoned() {
        return Err(internal_error());
    }

    Ok(PreparedComputation {
        startable,
        legend,
        _lease: lease,
        _cache_lease: cache_lease,
    })
}

/// The width of the widest thread of `settings`, in pixels of `rect`.
fn widest_px(settings: &Settings, rect: Rect<usize>) -> f32 {
    let palette = settings.palette();
    let widths = palette
        .iter()
        .map(|thread| settings.thread_width_px(thread.style, rect.width, rect.height));
    widths.fold(0., f32::max)
}

/// Everything a computation needs except the walker and the criterion, which
/// pick its type, together with the nails and the schedule.
struct Parts<B, P> {
    exec: PoolExec,
    board: B,
    schedule: P,
}

impl<N, P> Parts<Ellipse<N>, P>
where
    N: NailShape + 'static,
    Ellipse<N>: Send + Sync + 'static,
    P: IntoSchedule + 'static,
    P::Schedule: Send,
    <P::Schedule as Schedule>::Plane: Send + Sync,
{
    /// Picks the raster of `settings` and its walker, with the budget share of
    /// its cache.
    fn walk(
        self,
        settings: &Settings,
        rect: Rect<usize>,
        cancel: &AtomicBool,
        progress: &Progress,
    ) -> Result<(Box<dyn Startable>, Option<Lease<'static>>), PrepareError> {
        match settings.tracing {
            Tracing::Pixel => self.with_raster(settings, rect, cancel, progress, Line),
            Tracing::Antialiased => {
                let strip = Strip::new(widest_px(settings, rect));
                self.with_raster(settings, rect, cancel, progress, strip)
            }
        }
    }

    /// Picks the walker of `settings` for `raster`.
    fn with_raster<R>(
        self,
        settings: &Settings,
        rect: Rect<usize>,
        cancel: &AtomicBool,
        progress: &Progress,
        raster: R,
    ) -> Result<(Box<dyn Startable>, Option<Lease<'static>>), PrepareError>
    where
        R: Raster<Hit: Send + Sync> + Send + Sync + 'static,
    {
        if !settings.cached {
            return Ok((self.with_walk(settings, Clip::with_raster(raster)), None));
        }
        progress.enter(Stage::Cache);
        // `estimate` is an upper bound of the cache, known without building it.
        let estimate = Cached::estimate_with(&raster, self.board.segments());
        let mut lease = memory::try_lease(estimate).ok_or_else(|| cache_out_of_memory(estimate))?;
        if cancel.load(Ordering::Relaxed) {
            return Err(PrepareError::Cancelled);
        }
        let walk = Cached::from_segments_with(raster, self.board.segments(), rect, estimate)
            .map_err(|error| cache_out_of_memory(error.needed))?;
        lease.shrink_to(walk.bytes());
        Ok((self.with_walk(settings, walk), Some(lease)))
    }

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
        PoolExec: ComputationExecutor<Ellipse<N>, W, C, <P::Schedule as Schedule>::Plane>,
        Ready<Ellipse<N>, W, C, P, PoolExec>: Startable,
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

/// What a line wears out with `settings` in an image of `rect` pixels. The
/// opacity of the only thread goes in here, and its width in pixels if the
/// lines are one pixel wide, so that changing them does not rebuild the
/// computation; several bring their own in the schedule.
pub fn decay_from(settings: Settings, rect: Rect<usize>) -> Decay {
    let decay = Decay::Flat(frac(settings.decay));
    if settings.mode == Mode::Multi {
        return decay;
    }
    let style = settings.mono.style;
    // With anti-aliasing the coverage of each pixel already counts the width.
    let width = match settings.tracing {
        Tracing::Pixel => settings.thread_width_px(style, rect.width, rect.height),
        Tracing::Antialiased => 1.,
    };
    decay.with_opacity(style.opacity * width)
}

fn frac(value: f32) -> Frac {
    if value >= 1. {
        Frac::MAX
    } else {
        Frac::from_num(value.max(0.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uom::si::f32::Length;

    #[test]
    fn the_only_thread_wears_as_much_as_it_covers_of_a_pixel() {
        let mut settings = Settings::default();
        settings.decay = 0.25;
        settings.mono.style.opacity = 0.5;
        // 300 pixels on 300 mm: one per millimetre.
        let rect = Rect::new(300, 300);
        let wear = |settings: &mut Settings, width: f32| {
            settings.mono.style.width = Length::new::<uom::si::length::millimeter>(width);
            match decay_from(*settings, rect) {
                Decay::Flat(amount) => amount.to_num::<f64>(),
                Decay::Percentage(_) => panic!("a flat decay"),
            }
        };
        assert!((wear(&mut settings, 0.5) - 0.0625).abs() < 1e-6);
        assert!((wear(&mut settings, 2.) - 0.25).abs() < 1e-6);
        // No more than the whole energy.
        assert!(wear(&mut settings, 20.) > 0.999_999);

        settings.tracing = Tracing::Antialiased;
        assert!((wear(&mut settings, 2.) - 0.125).abs() < 1e-6);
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
}
