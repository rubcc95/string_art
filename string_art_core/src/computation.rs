//! The step-by-step computation: the only place that puts the traits together.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::Executor;
use crate::board::{Board, SegmentId};
use crate::criterion::Criterion;
use crate::decay::Decay;
use crate::geometry::{Rect, Segment};
use crate::num::Frac;
use crate::plane::Plane;
use crate::schedule::Schedule;
use crate::walk::Walk;

pub use search::{Best, Search, Slot};

/// An executor that can run the search of a computation on board `B`, walker
/// `W`, criterion `C` and plane `P`.
pub trait ComputationExecutor<B: Board, W, C: Criterion, P: Plane = Vec<Frac>>:
    for<'a> Executor<Slot<B::Anchor, C::Score>, Search<'a, B, W, C, P>>
{
}

impl<X, B, W, C, P> ComputationExecutor<B, W, C, P> for X
where
    B: Board,
    C: Criterion,
    P: Plane,
    X: for<'a> Executor<Slot<B::Anchor, C::Score>, Search<'a, B, W, C, P>>,
{
}

mod search {
    use std::ops::Range;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::Work;
    use crate::board::{Board, SegmentId};
    use crate::criterion::Criterion;
    use crate::geometry::Rect;
    use crate::num::Frac;
    use crate::plane::Plane;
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
    pub struct Search<'a, B: Board, W, C: Criterion, P = Vec<Frac>> {
        pub(super) board: &'a B,
        pub(super) walk: &'a W,
        pub(super) criterion: &'a C,
        pub(super) used: &'a [bool],
        pub(super) anchor: &'a B::Anchor,
        pub(super) plane: &'a P,
        pub(super) state: &'a C::State,
        pub(super) rect: Rect<usize>,
        pub(super) width: f32,
        pub(super) degree: usize,
        pub(super) per_batch: usize,
        pub(super) cancel: Option<&'a AtomicBool>,
    }

    impl<B: Board, W, C: Criterion, P> Search<'_, B, W, C, P> {
        /// The candidates of batch `index`.
        #[inline]
        fn range(&self, index: usize) -> Range<usize> {
            let start = index.saturating_mul(self.per_batch).min(self.degree);
            start..start.saturating_add(self.per_batch).min(self.degree)
        }
    }

    impl<B, W, C, P> Work<Slot<B::Anchor, C::Score>> for Search<'_, B, W, C, P>
    where
        B: Board,
        W: Walk,
        C: Criterion,
        P: Plane,
    {
        fn run(&self, index: usize, best: &mut Slot<B::Anchor, C::Score>) {
            *best = None;
            if self
                .cancel
                .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
            {
                return;
            }
            let (criterion, state, plane) = (self.criterion, self.state, self.plane);
            for candidate in self.board.neighbors(self.anchor, self.range(index)) {
                if self.used[candidate.id] {
                    continue;
                }

                let mut acc = C::Acc::default();
                self.walk.for_each(
                    &self.rect,
                    candidate.id,
                    candidate.segment,
                    self.width,
                    |pixel, coverage| {
                        criterion.add(state, &mut acc, plane, pixel, coverage);
                    },
                );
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
/// It owns a board `B`, a walker `W`, a criterion `C`, a schedule `S` (which
/// owns the layers and their planes), and runs the search on `X`. It is the
/// only one that knows all of them: it walks the candidates, feeds their pixels
/// to the criterion, decays the drawn lines, keeps the drawn segments and the
/// anchor of every layer, and rebuilds the state of the criterion whenever the
/// schedule refreshes a layer.
pub struct Computation<B: Board, W, C: Criterion, S: Schedule, X> {
    exec: X,
    board: B,
    walk: W,
    criterion: C,
    schedule: S,
    decay: Decay,
    /// The decay of every layer: `decay` scaled by the opacity of its thread.
    decays: Vec<Decay>,
    /// The needle of every layer.
    anchors: Vec<B::Anchor>,
    /// The state of the criterion for every layer.
    states: Vec<C::State>,
    /// Segments already drawn, by id.
    used: Vec<bool>,
    bufs: Vec<Slot<B::Anchor, C::Score>>,
}

impl<B: Board, W, C: Criterion, S: Schedule, X> Computation<B, W, C, S, X> {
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

    /// The rectangle the schedule's planes cover.
    pub fn rect(&self) -> Rect<usize> {
        self.schedule.rect()
    }

    /// Where the needle of `layer` is.
    pub fn anchor(&self, layer: usize) -> &B::Anchor {
        &self.anchors[layer]
    }

    /// Whether segment `id` has been drawn.
    pub fn is_used(&self, id: SegmentId) -> bool {
        self.used[id]
    }

    /// The decay of an opaque thread.
    pub fn decay(&self) -> Decay {
        self.decay
    }
}

/// The best candidate from `anchor` on `plane`.
#[allow(clippy::too_many_arguments)]
fn search<B, W, C, P, X>(
    exec: &X,
    board: &B,
    walk: &W,
    criterion: &C,
    used: &[bool],
    bufs: &mut [Slot<B::Anchor, C::Score>],
    anchor: &B::Anchor,
    state: &C::State,
    plane: &P,
    rect: Rect<usize>,
    width: f32,
    cancel: Option<&AtomicBool>,
) -> Option<Best<B::Anchor, C::Score>>
where
    B: Board,
    W: Walk,
    C: Criterion,
    P: Plane,
    X: ComputationExecutor<B, W, C, P>,
{
    let degree = board.degree(anchor);
    let work = Search {
        board,
        walk,
        criterion,
        used,
        anchor,
        plane,
        state,
        rect,
        width,
        degree,
        per_batch: degree.div_ceil(bufs.len()),
        cancel,
    };
    exec.for_each(bufs, work);
    bufs.iter_mut()
        .filter_map(Option::take)
        .max_by(|a, b| (a.score, a.id).cmp(&(b.score, b.id)))
}

/// Draws segment `id` on `plane`: decays its pixels and keeps the criterion in
/// sync with what the plane shows.
#[allow(clippy::too_many_arguments)]
fn draw<B, W, C, P>(
    board: &B,
    walk: &W,
    criterion: &C,
    state: &mut C::State,
    plane: &mut P,
    rect: &Rect<usize>,
    width: f32,
    decay: Decay,
    id: SegmentId,
) where
    B: Board,
    W: Walk,
    C: Criterion,
    P: Plane,
{
    let segment = board.segment(id);
    walk.for_each(rect, id, segment, width, |pixel, coverage| {
        let slot = plane.get_mut(pixel);
        let weight = decay.apply(*slot, coverage);
        *slot = weight;
        let visible = plane.get(pixel);
        criterion.update(state, pixel, visible);
    });
}

impl<B, W, C, S, X> Computation<B, W, C, S, X>
where
    B: Board,
    W: Walk,
    C: Criterion,
    S: Schedule,
    X: ComputationExecutor<B, W, C, S::Plane>,
{
    /// Starts the computation: every layer starts at the start of the board
    /// and moves to the end of its best line, without drawing it.
    pub fn new(exec: X, board: B, walk: W, criterion: C, schedule: S, decay: Decay) -> Self {
        static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);
        match Self::new_with_cancel(exec, board, walk, criterion, schedule, decay, &NEVER_CANCEL) {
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
        schedule: S,
        decay: Decay,
        cancel: &AtomicBool,
    ) -> Result<Self, Cancelled> {
        let workers = exec.workers().max(1);
        let rect = schedule.rect();
        let layer_count = schedule.layers().len();
        let decays: Vec<Decay> = (0..layer_count)
            .map(|layer| decay.with_opacity(schedule.opacity(layer)))
            .collect();
        let start = board.start();
        let mut anchors = vec![start; layer_count];
        let mut states = Vec::with_capacity(layer_count);
        let used = vec![false; board.len()];
        let mut bufs = vec![None; workers];

        for (index, (plane, width)) in schedule.layers().enumerate() {
            assert_eq!(plane.len(), rect.area(), "plane must cover schedule rect");
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled);
            }
            let state = criterion.init(rect, plane, decays[index]);
            if let Some(best) = search(
                &exec,
                &board,
                &walk,
                &criterion,
                &used,
                &mut bufs,
                &anchors[index],
                &state,
                plane,
                rect,
                width,
                Some(cancel),
            ) {
                anchors[index] = best.anchor;
            }
            states.push(state);
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled);
            }
        }

        Ok(Self {
            exec,
            board,
            walk,
            criterion,
            schedule,
            decay,
            decays,
            anchors,
            states,
            used,
            bufs,
        })
    }

    /// Steps left, if the schedule knows.
    pub fn remaining(&self) -> Option<usize> {
        self.schedule.remaining()
    }
}

impl<B, W, C, S, X> Iterator for Computation<B, W, C, S, X>
where
    B: Board,
    W: Walk,
    C: Criterion,
    S: Schedule,
    X: ComputationExecutor<B, W, C, S::Plane>,
{
    type Item = Result<Step<B::Anchor>, StepError>;

    fn next(&mut self) -> Option<Self::Item> {
        let rect = self.schedule.rect();
        let (criterion, states, decays) = (&self.criterion, &mut self.states, &self.decays);
        let active = self.schedule.next(|i, plane| {
            states[i] = criterion.init(rect, plane, decays[i]);
        })?;
        let layer = active.index;
        if layer >= self.anchors.len() {
            return Some(Err(StepError));
        }
        let best = search(
            &self.exec,
            &self.board,
            &self.walk,
            &self.criterion,
            &self.used,
            &mut self.bufs,
            &self.anchors[layer],
            &self.states[layer],
            active.plane,
            rect,
            active.width,
            None,
        )?;
        match self.used.get_mut(best.id) {
            Some(used) => *used = true,
            None => return Some(Err(StepError)),
        }
        let anchor = core::mem::replace(&mut self.anchors[layer], best.anchor);
        draw(
            &self.board,
            &self.walk,
            &self.criterion,
            &mut self.states[layer],
            active.plane,
            &rect,
            active.width,
            self.decays[layer],
            best.id,
        );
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
