use std::convert::Infallible;
use std::iter::FusedIterator;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Executor;
use crate::board::{Board, IntoBoard};
use crate::criterion::Criterion;
use crate::decay::Decay;
use crate::geometry::{Rect, Segment};
use crate::num::Frac;
use crate::walk::Walk;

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

    /// Width, in pixels, of the thread of the color map at position `slot`.
    /// It reaches the walker and the criterion, which ignore it unless they
    /// anti-alias. One pixel is the default.
    fn width(&self, _slot: usize) -> f32 {
        1.0
    }

    /// Whether the pipeline changed the weights of its color maps since the
    /// last call (clearing the flag). Checked by the computation right after
    /// each [`Iterator::next`] so it can rebuild the state of the criterion.
    /// Never changing them is the default.
    fn take_weights_changed(&mut self) -> bool {
        false
    }

    /// Weights of the color of `index` the pipeline keeps out of its map (for
    /// the pixels it does not show yet), if any. The computation applies the
    /// decay of every chosen segment to them too, so they arrive already
    /// worn when shown. None is the default.
    fn hidden_weights_mut(&mut self, _index: &Self::Index) -> Option<&mut [Frac]> {
        None
    }
}

/// Something that becomes a [`Pipeline`] once the board is known, like
/// [`IntoBoard`] does for the board. It is what [`Computation::new`] takes, so
/// a pipeline that depends on the shape of the board is built with it instead
/// of being half-built until the computation tells it.
///
/// Every [`Pipeline`] is an `IntoPipeline` of itself.
pub trait IntoPipeline<B: Board> {
    type Pipeline: Pipeline<Anchor = B::Anchor>;
    /// Why the pipeline could not be built; [`Infallible`] if it cannot fail.
    type Error;

    /// Builds the pipeline for `board`, whose weight maps cover `rect`.
    fn into_pipeline(self, board: &B, rect: Rect<usize>) -> Result<Self::Pipeline, Self::Error>;
}

impl<B, P> IntoPipeline<B> for P
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
{
    type Pipeline = P;
    type Error = Infallible;

    #[inline]
    fn into_pipeline(self, _: &B, _: Rect<usize>) -> Result<P, Infallible> {
        Ok(self)
    }
}

pub trait ComputationExecutor<B, P, C, W>:
    for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, C, W>>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    C: Criterion,
    W: Walk,
{
}

impl<T, B, P, C, W> ComputationExecutor<B, P, C, W> for T
where
    T: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, C, W>>,
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    C: Criterion,
    W: Walk,
{
}

use internal::*;
mod internal {
    use super::{Pipeline, Walk};
    use crate::Work;
    use crate::board::{Board, SegmentRef as _};
    use crate::criterion::Criterion;
    use crate::num::Frac;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub struct ComputationWork<'a, B, P: Pipeline, C: Criterion, W> {
        pub board: &'a B,
        pub anchor: &'a P::Anchor,
        pub weights: &'a [Frac],
        pub width: f32,
        pub walk: &'a W,
        pub criterion: &'a C,
        pub scores: &'a C::Scores,
        pub cancel: Option<&'a AtomicBool>,
    }

    impl<'a, B, P, C, W> Work<WorkBuffer<P, C>> for ComputationWork<'a, B, P, C, W>
    where
        B: Board,
        P: Pipeline<Anchor = B::Anchor>,
        C: Criterion,
        W: Walk,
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
                    self.width,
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

    pub type WorkBuffer<P, C> =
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
/// `C` decides which line is drawn next (see [`crate::criterion`]) and `W` how
/// the pixels of each segment are visited (see [`crate::walk`]). Neither has a
/// default: they are chosen by the caller.
pub struct Computation<B, P: Pipeline, X, C: Criterion, W: Walk> {
    pipeline: P,
    inner: Inner<B, P, X, C, W>,
}

#[derive(Debug, thiserror::Error)]
#[error("The length of the color map buffer does not match the length of the rectangle area.")]
pub struct RectAreaError;

/// Why a computation could not be built.
///
/// `E` is the error of the walker factory and `F` the one of the pipeline
/// ([`IntoPipeline::Error`]); each is [`Infallible`] for those that cannot
/// fail.
#[derive(Debug, thiserror::Error)]
pub enum ComputationError<E = Infallible, F = Infallible> {
    #[error(transparent)]
    Area(#[from] RectAreaError),
    #[error("The computation was cancelled.")]
    Cancelled,
    #[error("{0}")]
    Walk(E),
    #[error("{0}")]
    Pipeline(F),
}

impl<B, P: Pipeline, X, C: Criterion, W: Walk> Computation<B, P, X, C, W> {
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
    /// The selection criterion it was created with.
    pub fn criterion(&self) -> &C {
        &self.inner.criterion
    }
    /// The pixel walker it was created with.
    pub fn walk(&self) -> &W {
        &self.inner.walk
    }
    /// Replaces the decay rule without rebuilding the board.
    ///
    /// Rebuilds the state of the criterion, which may depend on the decay.
    pub fn set_decay(&mut self, decay: Decay) {
        let inner = &mut self.inner;
        inner.decay = decay;
        for (scores, map) in inner.scores.iter_mut().zip(self.pipeline.color_maps()) {
            *scores = inner.criterion.init(inner.rect, &map.weights, decay);
        }
    }
    pub fn decay(&self) -> Decay {
        self.inner.decay
    }
}

impl<B, P, X, C, W> Computation<B, P, X, C, W>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    C: Criterion,
    W: Walk,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, C, W>>,
{
    /// Builds the board from `into_board` (sized from `par.workers()`), then
    /// the walker from the board with `make_walk` and the pipeline from the
    /// board with `into_pipeline`, and starts the computation.
    ///
    /// Never returns [`ComputationError::Cancelled`].
    pub fn new<T, I, E>(
        par: X,
        pipeline: I,
        into_board: T,
        rect: Rect<usize>,
        decay: Decay,
        criterion: C,
        make_walk: impl FnOnce(&B) -> Result<W, E>,
    ) -> Result<Self, ComputationError<E, I::Error>>
    where
        T: IntoBoard<Board = B>,
        I: IntoPipeline<B, Pipeline = P>,
    {
        static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);
        Self::new_with_cancel(
            par,
            pipeline,
            into_board,
            rect,
            decay,
            criterion,
            make_walk,
            &NEVER_CANCEL,
        )
    }

    /// Same as [`Self::new`], but checks `cancel` while the first best line of
    /// every color map is resolved.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_cancel<T, I, E>(
        par: X,
        pipeline: I,
        into_board: T,
        rect: Rect<usize>,
        decay: Decay,
        criterion: C,
        make_walk: impl FnOnce(&B) -> Result<W, E>,
        cancel: &AtomicBool,
    ) -> Result<Self, ComputationError<E, I::Error>>
    where
        T: IntoBoard<Board = B>,
        I: IntoPipeline<B, Pipeline = P>,
    {
        let workers = par.workers();
        let board = into_board.into_board(workers);
        let walk = make_walk(&board).map_err(ComputationError::Walk)?;
        let pipeline = pipeline
            .into_pipeline(&board, rect)
            .map_err(ComputationError::Pipeline)?;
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
        let widths: Vec<f32> = (0..this.pipeline.color_maps().len())
            .map(|slot| this.pipeline.width(slot))
            .collect();
        for (slot, map) in this.pipeline.color_maps_mut().iter_mut().enumerate() {
            if map.weights.len() != map_len {
                return Err(ComputationError::Area(RectAreaError));
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(ComputationError::Cancelled);
            }
            let scores = this.inner.criterion.init(rect, &map.weights, decay);
            this.inner.scores.push(scores);
            if let Some(line) = this
                .inner
                .get_best_line(map, slot, widths[slot], Some(cancel))
            {
                map.anchor = line.anchor;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(ComputationError::Cancelled);
            }
        }
        Ok(this)
    }
}

impl<B, P, X, C, W> Iterator for Computation<B, P, X, C, W>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    C: Criterion,
    W: Walk,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, C, W>>,
{
    type Item = Result<Step<P>, StepError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.pipeline.next().and_then(|index| {
            if self.pipeline.take_weights_changed() {
                let inner = &mut self.inner;
                for (scores, map) in inner.scores.iter_mut().zip(self.pipeline.color_maps()) {
                    *scores = inner.criterion.init(inner.rect, &map.weights, inner.decay);
                }
            }
            let slot: usize = index.clone().into();
            let width = self.pipeline.width(slot);
            let map = self.pipeline.color_map_mut(&index);
            let inner = &mut self.inner;
            let chosen = inner.get_best_line(map, slot, width, None).map(|line| {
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
                    width,
                    &mut map.weights,
                    &mut inner.scores[slot],
                    inner.decay,
                );
                Ok((
                    line.segment_idx,
                    Step {
                        color: index.clone(),
                        anchor,
                        segment: *segment.get_segment(),
                    },
                ))
            });
            // The weights the pipeline keeps hidden wear out too.
            chosen.map(|result| {
                result.map(|(key, step)| {
                    if let Some(hidden) = self.pipeline.hidden_weights_mut(&step.color) {
                        let decay = self.inner.decay;
                        self.inner
                            .walk
                            .for_each(key, &step.segment, width, |index, coverage| {
                                hidden[index] = decay.apply(hidden[index], coverage);
                            });
                    }
                    step
                })
            })
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.pipeline.size_hint()
    }
}

impl<B, P, X, C, W> ExactSizeIterator for Computation<B, P, X, C, W>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor> + ExactSizeIterator,
    C: Criterion,
    W: Walk,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, C, W>>,
{
    fn len(&self) -> usize {
        self.pipeline.len()
    }
}

impl<B, P, X, C, W> FusedIterator for Computation<B, P, X, C, W>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor> + FusedIterator,
    C: Criterion,
    W: Walk,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, C, W>>,
{
}

#[derive(Debug, thiserror::Error)]
#[error("Computation error")]
pub struct StepError;

struct Inner<B, P: Pipeline, X, C: Criterion, W> {
    par: X,
    board: B,
    decay: Decay,
    rect: Rect<usize>,
    bufs: Vec<WorkBuffer<P, C>>,
    walk: W,
    criterion: C,
    /// State of the criterion, one per color map, by `P::Index` position.
    scores: Vec<C::Scores>,
}

impl<B, P, X, C, W> Inner<B, P, X, C, W>
where
    B: Board,
    P: Pipeline<Anchor = B::Anchor>,
    C: Criterion,
    W: Walk,
    X: for<'a> Executor<WorkBuffer<P, C>, ComputationWork<'a, B, P, C, W>>,
{
    fn get_best_line(
        &mut self,
        map: &ColorMap<P::Anchor, P::Color>,
        slot: usize,
        width: f32,
        cancel: Option<&AtomicBool>,
    ) -> Option<NextLine<B::Anchor>> {
        let work = ComputationWork {
            board: &self.board,
            anchor: &map.anchor,
            weights: &map.weights,
            width,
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
    pub segment: Segment<f32>,
}
