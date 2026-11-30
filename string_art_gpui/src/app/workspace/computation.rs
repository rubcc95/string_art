//! Object-safe view of a [`string_art::Computation`].
//!
//! The pixel walker and the selection criterion are type parameters of the
//! core computation, so every combination the settings allow is a different
//! type. The app keeps them behind `Box<dyn Computation>`: one virtual call per
//! step, while the search loop inside each step stays monomorphized.
//!
//! The pipeline is fixed to [`Pipe`] because the app needs its thread count and
//! its step type; the board, the executor, the walker and the criterion are
//! free. The executor only has to say whether a batch panicked ([`Poison`]);
//! whether it needs `Send`/`Sync` on the work is checked by the core bound.

use string_art::{
    Board, Decay, Monocolor, PixelWalk,
    computation::{ComputationExecutor, StepError},
    criterion::Criterion,
    geometry::Rect,
    nails::{Anchor, circular::Direction},
};

use crate::exec::GpuiExec;

/// The pipeline every computation of the app draws.
pub(crate) type Pipe = Monocolor<Anchor<Direction>>;

/// One step of a computation of the app.
pub(crate) type Step = string_art::computation::Step<Pipe>;

/// An executor that can report a panicking batch.
pub(crate) trait Poison {
    /// Whether a batch panicked. From then on the results of the computation
    /// must be discarded.
    fn is_poisoned(&self) -> bool;
}

impl Poison for GpuiExec {
    fn is_poisoned(&self) -> bool {
        GpuiExec::is_poisoned(self)
    }
}

/// A computation the app can run, whatever its walker and criterion.
///
/// `Send` because the driver moves it to a background task.
pub(crate) trait Computation: Send {
    /// Computes the next line. `None` once the pipeline is over.
    fn step(&mut self) -> Option<Result<Step, StepError>>;

    /// Lines left.
    fn len(&self) -> usize;

    /// Size of the weight map, in computation pixels.
    fn rect(&self) -> Rect<usize>;

    /// Whether a batch of the executor panicked.
    fn is_poisoned(&self) -> bool;

    fn set_decay(&mut self, decay: Decay);

    /// Number of lines the pipeline yields from now on.
    fn set_threads(&mut self, threads: u32);
}

impl<B, X, W, C> Computation for string_art::Computation<B, Pipe, X, W, C>
where
    B: Board<Anchor = Anchor<Direction>>,
    X: ComputationExecutor<B, Pipe, W, C> + Poison,
    W: PixelWalk,
    C: Criterion,
    Self: Send,
{
    fn step(&mut self) -> Option<Result<Step, StepError>> {
        Iterator::next(self)
    }

    fn len(&self) -> usize {
        ExactSizeIterator::len(self)
    }

    fn rect(&self) -> Rect<usize> {
        *string_art::Computation::rect(self)
    }

    fn is_poisoned(&self) -> bool {
        self.par().is_poisoned()
    }

    fn set_decay(&mut self, decay: Decay) {
        string_art::Computation::set_decay(self, decay);
    }

    fn set_threads(&mut self, threads: u32) {
        self.pipeline_mut().set_threads(threads);
    }
}
