use std::iter::FusedIterator;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::criterion::{Criterion, Mean};
use crate::num::Frac;
#[cfg(feature = "clip")]
use crate::walk::Clip;
use crate::walk::PixelWalk;
#[cfg(feature = "cached")]
use crate::walk::{CacheTooLarge, Cached};
use crate::*;
use board::*;
use geometry::Rect;

pub struct ColorMap<A, C> {
    pub anchor: A,
    pub color: C,
    pub weights: Vec<Frac>,
}

/// Sequence of colors to draw, with one [`ColorMap`] per color.
///
/// `Index::into()` must be the position of its map in [`Self::color_maps`]:
/// the computation keeps the state of the [`Criterion`] by that position.
pub trait Pipeline: Iterator<Item = Self::Index> {
    type Anchor: Clone;
    type Color: Clone;
    type Index: Clone + Into<usize>;

    fn color_map(&self, index: &Self::Index) -> &ColorMap<Self::Anchor, Self::Color>;
    fn color_map_mut(&mut self, index: &Self::Index) -> &mut ColorMap<Self::Anchor, Self::Color>;
    fn color_maps(&self) -> &[ColorMap<Self::Anchor, Self::Color>];
    fn color_maps_mut(&mut self) -> &mut [ColorMap<Self::Anchor, Self::Color>];
}

pub trait ComputationExecutor<B, P, W, C = Mean>:
    for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, W, C>>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    W: PixelWalk,
    C: Criterion,
{
}

impl<T, B, P, W, C> ComputationExecutor<B, P, W, C> for T
where
    T: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, W, C>>,
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    W: PixelWalk,
    C: Criterion,
{
}
use internal::*;
mod internal {

    use super::{Pipeline, PixelWalk};
    use crate::criterion::{Criterion, Mean};
    use crate::{Board, Frac, Work, board::SegmentRef as _};
    use std::sync::atomic::{AtomicBool, Ordering};

    pub struct ComputationWork<'a, B, P: Pipeline, W, C: Criterion = Mean> {
        pub board: &'a B,
        pub anchor: &'a P::Anchor,
        pub weights: &'a [Frac],
        pub walk: &'a W,
        pub criterion: &'a C,
        pub scores: &'a C::Scores,
        pub cancel: Option<&'a AtomicBool>,
    }

    impl<'a, B, P, W, C> Work<WorkBuffer<P, C>> for ComputationWork<'a, B, P, W, C>
    where
        B: Board,
        P: Pipeline<Anchor = B::Anchor>,
        W: PixelWalk,
        C: Criterion,
    {
        fn run(&self, i: usize, next_line: &mut WorkBuffer<P, C>) {
            *next_line = None;
            if self
                .cancel
                .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
            {
                return;
            }
            for segment in self.board.batch(self.anchor, i) {
                let board_segment = segment.segment();
                if board_segment.is_used() {
                    continue;
                }

                let weight = self.criterion.score(
                    self.walk,
                    segment.index(),
                    board_segment,
                    self.weights,
                    self.scores,
                );

                let better = match next_line {
                    Some(current) => {
                        (weight, segment.index()) > (current.weight, current.next.segment_idx)
                    }
                    None => true,
                };
                if better {
                    *next_line = Some(NextLineWeighted {
                        weight,
                        next: NextLine {
                            segment_idx: segment.index(),
                            anchor: segment.anchor(),
                        },
                    });
                }
            }
        }
    }

    pub type WorkBuffer<P, C = Mean> =
        Option<NextLineWeighted<<P as Pipeline>::Anchor, <C as Criterion>::Score>>;

    #[derive(Clone)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct NextLineWeighted<A, S> {
        pub next: NextLine<A>,
        pub weight: S,
    }

    #[derive(Clone, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct NextLine<A> {
        pub segment_idx: usize,
        pub anchor: A,
    }

    impl<A: Default, S: Default> Default for NextLineWeighted<A, S> {
        fn default() -> Self {
            Self {
                next: Default::default(),
                weight: S::default(),
            }
        }
    }
}

/// The step-by-step computation.
///
/// `C` decides which line is drawn next; see [`crate::criterion`]. It defaults
/// to [`Mean`], the original criterion.
pub struct Computation<B, P: Pipeline, X, W: PixelWalk, C: Criterion = Mean> {
    pipeline: P,
    inner: Inner<B, P, X, W, C>,
}

#[derive(Debug, thiserror::Error)]
#[error("The length of the color map buffer does not match the length of the rectangle area.")]
pub struct RectAreaError;

#[derive(Debug, thiserror::Error)]
pub enum ComputationError {
    #[error(transparent)]
    Area(#[from] RectAreaError),
    #[error("The computation was cancelled.")]
    Cancelled,
}

#[cfg(feature = "cached")]
#[derive(Debug, thiserror::Error)]
pub enum CachedError {
    #[error(transparent)]
    Area(#[from] RectAreaError),
    #[error(transparent)]
    Cache(#[from] CacheTooLarge),
}

impl<B, P: Pipeline, X, W: PixelWalk, C: Criterion> Computation<B, P, X, W, C> {
    pub fn board(&self) -> &B {
        &self.inner.board
    }
    pub fn rect(&self) -> &Rect<usize> {
        &self.inner.rect
    }
    pub fn pipeline(&self) -> &P {
        &self.pipeline
    }
    /// Mutable access to the pipeline, for settings that only affect it (such
    /// as the number of threads) and do not require rebuilding the board.
    ///
    /// Changing the weights of a color map through it leaves the state of the
    /// criterion stale.
    pub fn pipeline_mut(&mut self) -> &mut P {
        &mut self.pipeline
    }
    /// The execution backend it was created with.
    pub fn par(&self) -> &X {
        &self.inner.par
    }
    /// The pixel walker it was created with.
    pub fn walk(&self) -> &W {
        &self.inner.walk
    }
    /// The selection criterion it was created with.
    pub fn criterion(&self) -> &C {
        &self.inner.criterion
    }
    /// Replaces the decay rule without rebuilding the board.
    ///
    /// Rebuilds the state of the criterion, which may depend on the decay
    /// (nothing to do for [`Mean`]).
    pub fn set_decay(&mut self, decay: decay::Decay) {
        let inner = &mut self.inner;
        inner.decay = decay;
        for (scores, map) in inner.scores.iter_mut().zip(self.pipeline.color_maps()) {
            *scores = inner.criterion.init(inner.rect, &map.weights, decay);
        }
    }
    pub fn decay(&self) -> decay::Decay {
        self.inner.decay
    }
}

impl<B, P, X, W, C> Computation<B, P, X, W, C>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    W: PixelWalk,
    C: Criterion,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, W, C>>,
{
    /// Builds the computation from an already-constructed board, with the
    /// given selection criterion.
    ///
    /// `board` must have been produced with the same executor: its batches are
    /// sized from `par.workers()`.
    pub fn with_criterion(
        par: X,
        pipeline: P,
        board: B,
        rect: Rect<usize>,
        decay: decay::Decay,
        walk: W,
        criterion: C,
    ) -> Result<Self, RectAreaError> {
        static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);
        match Self::with_criterion_with_cancel(
            par,
            pipeline,
            board,
            rect,
            decay,
            walk,
            criterion,
            &NEVER_CANCEL,
        ) {
            Ok(this) => Ok(this),
            Err(ComputationError::Area(error)) => Err(error),
            Err(ComputationError::Cancelled) => unreachable!("the local token is never set"),
        }
    }

    /// Same as [`Self::with_criterion`], but checks `cancel` while the first
    /// best line of every color map is resolved.
    #[allow(clippy::too_many_arguments)]
    pub fn with_criterion_with_cancel(
        par: X,
        pipeline: P,
        board: B,
        rect: Rect<usize>,
        decay: decay::Decay,
        walk: W,
        criterion: C,
        cancel: &AtomicBool,
    ) -> Result<Self, ComputationError> {
        let workers = par.workers();
        let mut this = Self {
            pipeline,
            inner: Inner {
                par,
                board,
                rect,
                bufs: vec![None; workers],
                decay,
                walk,
                criterion,
                scores: Vec::new(),
            },
        };
        let map_len = rect.area();
        for (slot, map) in this.pipeline.color_maps_mut().iter_mut().enumerate() {
            if map.weights.len() != map_len {
                return Err(ComputationError::Area(RectAreaError));
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(ComputationError::Cancelled);
            }
            let scores = this.inner.criterion.init(rect, &map.weights, decay);
            this.inner.scores.push(scores);
            if let Some(line) = this.inner.get_best_line(map, slot, Some(cancel)) {
                map.anchor = line.anchor;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(ComputationError::Cancelled);
            }
        }
        Ok(this)
    }
}

impl<B, P, X, W> Computation<B, P, X, W>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    W: PixelWalk,
    X: for<'a> Executor<WorkBuffer<P>, ComputationWork<'a, B, P, W>>,
{
    /// Builds the computation from an already-constructed board, with the
    /// [`Mean`] criterion.
    ///
    /// `board` must have been produced with the same executor: its batches are
    /// sized from `par.workers()`.
    pub fn with_board(
        par: X,
        pipeline: P,
        board: B,
        rect: Rect<usize>,
        decay: decay::Decay,
        walk: W,
    ) -> Result<Self, RectAreaError> {
        Self::with_criterion(par, pipeline, board, rect, decay, walk, Mean)
    }

    /// Same as [`Self::with_board`], but checks `cancel` while the first best
    /// line of every color map is resolved.
    pub fn with_board_with_cancel(
        par: X,
        pipeline: P,
        board: B,
        rect: Rect<usize>,
        decay: decay::Decay,
        walk: W,
        cancel: &AtomicBool,
    ) -> Result<Self, ComputationError> {
        Self::with_criterion_with_cancel(par, pipeline, board, rect, decay, walk, Mean, cancel)
    }

    /// Builds the computation with a walker derived from the constructed board.
    pub fn new_with<T: IntoBoard<Board = B>>(
        par: X,
        pipeline: P,
        into_board: T,
        rect: Rect<usize>,
        decay: decay::Decay,
        make_walk: impl FnOnce(&B) -> W,
    ) -> Result<Self, RectAreaError> {
        let workers = par.workers();
        let board = into_board.into_board(workers);
        let walk = make_walk(&board);
        Self::with_board(par, pipeline, board, rect, decay, walk)
    }
}

#[cfg(feature = "clip")]
impl<B, P, X> Computation<B, P, X, Clip>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    X: for<'a> Executor<WorkBuffer<P>, ComputationWork<'a, B, P, Clip>>,
{
    pub fn new<T: IntoBoard<Board = B>>(
        par: X,
        pipeline: P,
        into_board: T,
        rect: Rect<usize>,
        decay: decay::Decay,
    ) -> Result<Self, RectAreaError> {
        Self::new_with(par, pipeline, into_board, rect, decay, |_| Clip::new(rect))
    }
}

#[cfg(feature = "cached")]
impl<B, P, X> Computation<B, P, X, Cached>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    X: for<'a> Executor<WorkBuffer<P>, ComputationWork<'a, B, P, Cached>>,
{
    /// Builds the computation with a fully precomputed line cache.
    ///
    /// `max_bytes` is a hard budget: if the cache would not fit, this returns
    /// [`CachedError::Cache`] before allocating anything.
    pub fn new_cached<T: IntoBoard<Board = B>>(
        par: X,
        pipeline: P,
        into_board: T,
        rect: Rect<usize>,
        decay: decay::Decay,
        max_bytes: usize,
    ) -> Result<Self, CachedError> {
        let workers = par.workers();
        let board = into_board.into_board(workers);
        let walk = Cached::from_board(&board, rect, max_bytes)?;
        Ok(Self::with_board(par, pipeline, board, rect, decay, walk)?)
    }
}

impl<B, P, X, W, C> Iterator for Computation<B, P, X, W, C>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    W: PixelWalk,
    C: Criterion,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, W, C>>,
{
    type Item = Result<Step<P>, StepError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.pipeline.next().and_then(|index| {
            let slot: usize = index.clone().into();
            let map = self.pipeline.color_map_mut(&index);
            let inner = &mut self.inner;
            inner.get_best_line(map, slot, None).map(|line| {
                let segment = match B::get_segment_mut(&mut inner.board, line.segment_idx) {
                    Some(segment) => segment,
                    None => return Err(StepError),
                };
                segment.set_used();
                let anchor = core::mem::replace(&mut map.anchor, line.anchor);
                inner.criterion.apply(
                    &inner.walk,
                    line.segment_idx,
                    segment.get_segment(),
                    &mut map.weights,
                    &mut inner.scores[slot],
                    inner.decay,
                );
                Ok(Step {
                    color: index,
                    anchor,
                    segment: *segment.get_segment(),
                })
            })
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.pipeline.size_hint()
    }
}

impl<B, P, X, W, C> ExactSizeIterator for Computation<B, P, X, W, C>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor> + ExactSizeIterator,
    W: PixelWalk,
    C: Criterion,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, W, C>>,
{
    fn len(&self) -> usize {
        self.pipeline.len()
    }
}

impl<B, P, X, W, C> FusedIterator for Computation<B, P, X, W, C>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor> + FusedIterator,
    W: PixelWalk,
    C: Criterion,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, W, C>>,
{
}

#[derive(Debug, thiserror::Error)]
#[error("Computation error")]
pub struct StepError;

struct Inner<B, P: Pipeline, X, W, C: Criterion> {
    par: X,
    board: B,
    decay: decay::Decay,
    rect: Rect<usize>,
    bufs: Vec<WorkBuffer<P, C>>,
    walk: W,
    criterion: C,
    /// State of the criterion, one per color map, by `P::Index` position.
    scores: Vec<C::Scores>,
}

impl<B, P, X, W, C> Inner<B, P, X, W, C>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    W: PixelWalk,
    C: Criterion,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, W, C>>,
{
    fn get_best_line(
        &mut self,
        map: &ColorMap<P::Anchor, P::Color>,
        slot: usize,
        cancel: Option<&AtomicBool>,
    ) -> Option<NextLine<B::Anchor>> {
        let work = ComputationWork {
            board: &self.board,
            anchor: &map.anchor,
            weights: &map.weights,
            walk: &self.walk,
            criterion: &self.criterion,
            scores: &self.scores[slot],
            cancel,
        };
        self.par.for_each(&mut self.bufs, work);
        self.bufs
            .iter_mut()
            .filter_map(|item| item.take())
            .max_by(|a, b| (a.weight, a.next.segment_idx).cmp(&(b.weight, b.next.segment_idx)))
            .map(|item| item.next)
    }
}

#[derive(Debug)]
pub struct Step<P: Pipeline> {
    pub color: P::Index,
    pub anchor: P::Anchor,
    pub segment: geometry::Segment<f32>,
}
