//! From the prepared image to a computation ready to run.

use std::ops::{Deref, DerefMut};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use rust_i18n::t;
use string_art::{
    Board, Cached, Clip, Criterion, Decay, Ellipse, Frac, Mean, Monochrome, SquaredError,
    SquaredErrorAlpha, Walk,
    computation::ComputationExecutor,
    ellipse,
    geometry::Rect,
    nails::{Anchor, Circular, NailShape, Point},
};

use crate::memory::{self, Lease};
use crate::pool::PoolExec;
use crate::settings::{SelectionCriterion, Settings};

use super::super::computation::{Computation, LineLegend, NailLegend, Ready, Startable};
use super::crop::PreparedImage;
use super::job::{PrepareError, out_of_memory};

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
    let legend: Arc<dyn LineLegend> =
        Arc::new(NailLegend::<N>::new(vec![settings.mono.colors.thread()]));

    let mut cache_lease = None;
    let walk = if settings.cached {
        // `estimate` is an upper bound of the cache, known without building it.
        let estimate = Cached::estimate(ellipse.segments());
        let mut lease = memory::try_lease(estimate).ok_or_else(|| cache_out_of_memory(estimate))?;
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

/// What each thread wears out with `settings`: its opacity scales the decay, and goes in here
/// so that changing it does not rebuild the computation.
pub fn decay_from(settings: Settings) -> Decay {
    Decay::Flat(frac(settings.decay)).with_opacity(settings.mono.style.opacity)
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
