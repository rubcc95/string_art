//! The step-by-step computation: the only place that puts the traits together.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::Executor;
use crate::board::{Board, SegmentId};
use crate::criterion::Criterion;
use crate::decay::Decay;
use crate::geometry::{Rect, Segment};
use crate::layer::Layers;
use crate::schedule::Schedule;
use crate::walk::Walk;

pub use search::{Best, Search, Slot};

/// An executor that can run the search of a computation on board `B`, walker
/// `W` and criterion `C`.
pub trait ComputationExecutor<B: Board, W, C: Criterion>:
    for<'a> Executor<Slot<B::Anchor, C::Score>, Search<'a, B, W, C>>
{
}

impl<X, B, W, C> ComputationExecutor<B, W, C> for X
where
    B: Board,
    C: Criterion,
    X: for<'a> Executor<Slot<B::Anchor, C::Score>, Search<'a, B, W, C>>,
{
}

mod search {
    use std::ops::Range;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::Work;
    use crate::board::{Board, SegmentId};
    use crate::criterion::Criterion;
    use crate::num::Frac;
    use crate::walk::Walk;

    /// The best candidate of a batch.
    #[derive(Clone, Debug)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct Best<A, S> {
        pub id: SegmentId,
        pub anchor: A,
        pub score: S,
    }

    /// What every batch of the search writes.
    pub type Slot<A, S> = Option<Best<A, S>>;

    /// The search of the best candidate from one anchor, split in batches.
    pub struct Search<'a, B: Board, W, C: Criterion> {
        pub(super) board: &'a B,
        pub(super) walk: &'a W,
        pub(super) criterion: &'a C,
        pub(super) used: &'a [bool],
        pub(super) anchor: &'a B::Anchor,
        pub(super) weights: &'a [Frac],
        pub(super) state: &'a C::State,
        pub(super) width: f32,
        pub(super) degree: usize,
        pub(super) per_batch: usize,
        pub(super) cancel: Option<&'a AtomicBool>,
    }

    impl<B: Board, W, C: Criterion> Search<'_, B, W, C> {
        /// The candidates of batch `index`.
        #[inline]
        fn range(&self, index: usize) -> Range<usize> {
            let start = index.saturating_mul(self.per_batch).min(self.degree);
            start..start.saturating_add(self.per_batch).min(self.degree)
        }
    }

    impl<B, W, C> Work<Slot<B::Anchor, C::Score>> for Search<'_, B, W, C>
    where
        B: Board,
        W: Walk,
        C: Criterion,
    {
        fn run(&self, index: usize, best: &mut Slot<B::Anchor, C::Score>) {
            *best = None;
            if self
                .cancel
                .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
            {
                return;
            }
            let (criterion, state, weights) = (self.criterion, self.state, self.weights);
            for candidate in self.board.neighbors(self.anchor, self.range(index)) {
                if self.used[candidate.id] {
                    continue;
                }

                let mut acc = C::Acc::default();
                self.walk
                    .for_each(candidate.id, candidate.segment, self.width, |pixel, coverage| {
                        criterion.add(state, &mut acc, pixel, weights[pixel], coverage);
                    });
                let score = criterion.finish(state, acc);

                let better = match best {
                    Some(current) => (score, candidate.id) > (current.score, current.id),
                    None => true,
                };
                if better {
                    *best = Some(Best {
                        id: candidate.id,
                        anchor: candidate.anchor,
                        score,
                    });
                }
            }
        }
    }
}

/// The computation was cancelled.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("The computation was cancelled.")]
pub struct Cancelled;

/// A step could not be completed.
#[derive(Debug, thiserror::Error)]
#[error("Computation error")]
pub struct StepError;

/// One drawn line.
#[derive(Clone, Debug)]
pub struct Step<A> {
    /// Position of the layer it was drawn for.
    pub layer: usize,
    /// Where the needle was before the line.
    pub anchor: A,
    pub segment: Segment<f32>,
}

/// The step-by-step computation.
///
/// It owns a board `B`, a walker `W`, a criterion `C`, the layers (of colors
/// `K`) and the schedule `S` that picks them, and runs the search on `X`. It is
/// the only one that knows all of them: it walks the candidates, feeds their
/// pixels to the criterion, decays the drawn lines, keeps the drawn segments
/// and the anchor of every layer, and rebuilds the state of the criterion
/// whenever the weights change.
pub struct Computation<B: Board, W, C: Criterion, S, X, K> {
    exec: X,
    board: B,
    walk: W,
    criterion: C,
    schedule: S,
    layers: Layers<K>,
    decay: Decay,
    /// The needle of every layer.
    anchors: Vec<B::Anchor>,
    /// The state of the criterion for every layer.
    states: Vec<C::State>,
    /// Segments already drawn, by id.
    used: Vec<bool>,
    bufs: Vec<Slot<B::Anchor, C::Score>>,
}

impl<B: Board, W, C: Criterion, S, X, K> Computation<B, W, C, S, X, K> {
    pub fn board(&self) -> &B {
        &self.board
    }

    pub fn walk(&self) -> &W {
        &self.walk
    }

    pub fn criterion(&self) -> &C {
        &self.criterion
    }

    /// The execution backend it was created with.
    pub fn exec(&self) -> &X {
        &self.exec
    }

    pub fn schedule(&self) -> &S {
        &self.schedule
    }

    /// Mutable access to the schedule, for settings that only affect it (such
    /// as the number of threads). It reaches the weights only through the
    /// canvas of its next step.
    pub fn schedule_mut(&mut self) -> &mut S {
        &mut self.schedule
    }

    pub fn layers(&self) -> &Layers<K> {
        &self.layers
    }

    /// The rectangle the layers cover.
    pub fn rect(&self) -> Rect<usize> {
        self.layers.rect()
    }

    /// Where the needle of `layer` is.
    pub fn anchor(&self, layer: usize) -> &B::Anchor {
        &self.anchors[layer]
    }

    /// Whether segment `id` has been drawn.
    pub fn is_used(&self, id: SegmentId) -> bool {
        self.used[id]
    }

    pub fn decay(&self) -> Decay {
        self.decay
    }

    /// Replaces the decay rule. Rebuilds the state of the criterion, which may
    /// depend on it.
    pub fn set_decay(&mut self, decay: Decay) {
        self.decay = decay;
        let rect = self.layers.rect();
        for (layer, state) in self.states.iter_mut().enumerate() {
            *state = self
                .criterion
                .init(rect, self.layers.weights(layer), decay);
        }
    }

    /// Rebuilds the state of every layer that changed through a canvas.
    fn refresh(&mut self) {
        let rect = self.layers.rect();
        for (layer, state) in self.states.iter_mut().enumerate() {
            if self.layers.take_dirty(layer) {
                *state = self
                    .criterion
                    .init(rect, self.layers.weights(layer), self.decay);
            }
        }
    }
}

impl<B, W, C, S, X, K> Computation<B, W, C, S, X, K>
where
    B: Board,
    W: Walk,
    C: Criterion,
    S: Schedule,
    X: ComputationExecutor<B, W, C>,
{
    /// Starts the computation: every layer starts at the start of the board
    /// and moves to the end of its best line, without drawing it.
    pub fn new(
        exec: X,
        board: B,
        walk: W,
        criterion: C,
        layers: Layers<K>,
        schedule: S,
        decay: Decay,
    ) -> Self {
        static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);
        match Self::new_with_cancel(
            exec,
            board,
            walk,
            criterion,
            layers,
            schedule,
            decay,
            &NEVER_CANCEL,
        ) {
            Ok(this) => this,
            Err(Cancelled) => unreachable!("never cancelled"),
        }
    }

    /// Same as [`Self::new`], but checks `cancel` while the first best line of
    /// every layer is resolved.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_cancel(
        exec: X,
        board: B,
        walk: W,
        criterion: C,
        mut layers: Layers<K>,
        mut schedule: S,
        decay: Decay,
        cancel: &AtomicBool,
    ) -> Result<Self, Cancelled> {
        schedule.prepare(&mut layers.canvas());
        let workers = exec.workers().max(1);
        let start = board.start();
        let mut this = Self {
            anchors: vec![start; layers.len()],
            states: Vec::with_capacity(layers.len()),
            used: vec![false; board.len()],
            bufs: vec![None; workers],
            exec,
            board,
            walk,
            criterion,
            schedule,
            layers,
            decay,
        };
        let rect = this.layers.rect();
        for layer in 0..this.layers.len() {
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled);
            }
            this.layers.take_dirty(layer);
            let state = this
                .criterion
                .init(rect, this.layers.weights(layer), decay);
            this.states.push(state);
            if let Some(best) = this.best(layer, Some(cancel)) {
                this.anchors[layer] = best.anchor;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled);
            }
        }
        Ok(this)
    }

    /// Steps left, if the schedule knows.
    pub fn remaining(&self) -> Option<usize> {
        self.schedule.remaining()
    }

    /// The best candidate from the anchor of `layer`.
    fn best(&mut self, layer: usize, cancel: Option<&AtomicBool>) -> Option<Best<B::Anchor, C::Score>> {
        let anchor = &self.anchors[layer];
        let degree = self.board.degree(anchor);
        let work = Search {
            board: &self.board,
            walk: &self.walk,
            criterion: &self.criterion,
            used: &self.used,
            anchor,
            weights: self.layers.weights(layer),
            state: &self.states[layer],
            width: self.layers.width(layer),
            degree,
            per_batch: degree.div_ceil(self.bufs.len()),
            cancel,
        };
        self.exec.for_each(&mut self.bufs, work);
        self.bufs
            .iter_mut()
            .filter_map(Option::take)
            .max_by(|a, b| (a.score, a.id).cmp(&(b.score, b.id)))
    }

    /// Draws segment `id` for `layer`: decays its pixels (and the hidden
    /// energy of the layer) and keeps the criterion in sync.
    fn draw(&mut self, layer: usize, id: SegmentId) {
        let segment = self.board.segment(id);
        let width = self.layers.width(layer);
        let decay = self.decay;
        let (criterion, state) = (&self.criterion, &mut self.states[layer]);
        let (weights, reserve) = self.layers.planes_mut(layer);
        self.walk.for_each(id, segment, width, |pixel, coverage| {
            let weight = decay.apply(weights[pixel], coverage);
            weights[pixel] = weight;
            criterion.update(state, pixel, weight);
        });
        // The energy the layer keeps hidden wears out too.
        if let Some(reserve) = reserve {
            self.walk.for_each(id, segment, width, |pixel, coverage| {
                reserve[pixel] = decay.apply(reserve[pixel], coverage);
            });
        }
    }
}

impl<B, W, C, S, X, K> Iterator for Computation<B, W, C, S, X, K>
where
    B: Board,
    W: Walk,
    C: Criterion,
    S: Schedule,
    X: ComputationExecutor<B, W, C>,
{
    type Item = Result<Step<B::Anchor>, StepError>;

    fn next(&mut self) -> Option<Self::Item> {
        let layer = self.schedule.next(&mut self.layers.canvas())?;
        self.refresh();
        if layer >= self.layers.len() {
            return Some(Err(StepError));
        }
        let best = self.best(layer, None)?;
        match self.used.get_mut(best.id) {
            Some(used) => *used = true,
            None => return Some(Err(StepError)),
        }
        let anchor = core::mem::replace(&mut self.anchors[layer], best.anchor);
        self.draw(layer, best.id);
        Some(Ok(Step {
            layer,
            anchor,
            segment: *self.board.segment(best.id),
        }))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self.schedule.remaining() {
            Some(left) => (0, Some(left)),
            None => (0, None),
        }
    }
}
