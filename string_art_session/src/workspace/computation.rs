//! Object-safe view of a [`string_art::Computation`].
//!
//! The nails, the pixel walker and the selection criterion are type parameters
//! of the core computation, so every combination the settings allow is a
//! different type. The app keeps them behind `Box<dyn Computation>`: one
//! virtual call per step, while the search loop inside each step stays
//! monomorphized.
//!
//! A core step is already made of indices: the position of its layer and an
//! anchor (`Anchor::nail`, `Anchor::link`). Each step leaves the computation
//! as a [`Line`] of those indices, `Copy` and no larger than the core step. What the indices mean (the name of each link,
//! the RGB of each color) is answered by a [`LineLegend`], built where the
//! types are known.
//!
//! The executor only has to say whether a batch panicked ([`Poison`]); whether
//! it needs `Send`/`Sync` on the work is checked by the core bound.

use std::marker::PhantomData;

use string_art::{
    Board, Criterion, Decay, Monochrome, Schedule, Walk,
    computation::{ComputationExecutor, Step, StepError},
    geometry::{Rect, Segment},
    nails::{Anchor, Link, NailShape},
};

use crate::pool::PoolExec;

/// One thread of the work, with the types of its computation reduced to
/// indices.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    /// Endpoints, in computation pixels.
    pub segment: Segment<f32>,
    /// Nail the thread starts from (`Anchor::idx`).
    #[allow(dead_code)] // Part of the result; read once it is exported.
    pub nail: u32,
    /// Position of the layer; see [`LineLegend::color`].
    pub color: u16,
    /// Link of the nail the thread leaves by (`Anchor::link`); see
    /// [`LineLegend::link`].
    #[allow(dead_code)] // Part of the result; read once it is exported.
    pub link: u8,
}

impl Line {
    /// Reduces a core step. Fails if an index does not fit; with the nails
    /// and layers of the app (at most 4096 nails and a few colors) it cannot.
    fn from_step(step: Step<Anchor>) -> Result<Self, StepError> {
        Ok(Self {
            segment: step.segment,
            nail: u32::try_from(step.anchor.nail).map_err(|_| StepError)?,
            color: u16::try_from(step.layer).map_err(|_| StepError)?,
            link: step.anchor.link.0,
        })
    }
}

/// Says what the indices of the [`Line`]s of one computation mean.
///
/// It outlives the computation: the lines stay as the result after the
/// computation is stopped and released.
pub trait LineLegend: Send + Sync {
    /// Name of the link [`Line::link`] of the nails, as the core displays it
    /// (it already reads as an instruction). `None` if there is no such link.
    #[allow(dead_code)] // Read once the result is exported.
    fn link(&self, link: u8) -> Option<String>;

    /// RGB of the layer [`Line::color`]. `None` if there is no such layer.
    #[allow(dead_code)] // Read once the result is exported.
    fn color(&self, color: u16) -> Option<[u8; 3]>;
}

/// The legend of a computation on nails `N`: the links come from the type,
/// the colors from its layers.
pub struct NailLegend<N> {
    #[allow(dead_code)] // Read once the result is exported.
    colors: Vec<[u8; 3]>,
    nails: PhantomData<fn() -> N>,
}

impl<N> NailLegend<N> {
    pub fn new(colors: Vec<[u8; 3]>) -> Self {
        Self {
            colors,
            nails: PhantomData,
        }
    }
}

impl<N: NailShape> LineLegend for NailLegend<N> {
    fn link(&self, link: u8) -> Option<String> {
        (link < N::LINKS).then(|| N::link_name(Link(link)).to_string())
    }

    fn color(&self, color: u16) -> Option<[u8; 3]> {
        self.colors.get(usize::from(color)).copied()
    }
}

/// An executor that can report a panicking batch.
pub trait Poison {
    /// Whether a batch panicked. From then on the results of the computation
    /// must be discarded.
    fn is_poisoned(&self) -> bool;
}

impl Poison for PoolExec {
    fn is_poisoned(&self) -> bool {
        PoolExec::is_poisoned(self)
    }
}

/// A computation the app can run, whatever its nails, walker, criterion and
/// schedule.
///
/// `Send` because the driver moves it to a background task.
pub trait Computation: Send {
    /// Computes the next line. `None` once the schedule is over.
    fn step(&mut self) -> Option<Result<Line, StepError>>;

    /// Whether a batch of the executor panicked.
    fn is_poisoned(&self) -> bool;
}

impl<B, W, C, S, X> Computation for string_art::Computation<B, W, C, S, X>
where
    B: Board<Anchor = Anchor>,
    W: Walk,
    C: Criterion,
    S: Schedule,
    X: ComputationExecutor<B, W, C, S::Plane> + Poison,
    Self: Send,
{
    fn step(&mut self) -> Option<Result<Line, StepError>> {
        Iterator::next(self).map(|step| step.and_then(Line::from_step))
    }

    fn is_poisoned(&self) -> bool {
        self.exec().is_poisoned()
    }
}

/// A prepared board, walker, criterion and schedule waiting for `decay` and
/// `threads` to start running. Must be started on a worker thread.
pub trait Startable: Send {
    /// Size of the weight map, in computation pixels.
    fn rect(&self) -> Rect<usize>;

    /// Sets how much each ring counts for each layer before it opens, as
    /// `factor(layer, ring)`. Nothing to do without rings.
    fn set_ring_factors(&mut self, factor: &dyn Fn(usize, usize) -> f32);

    /// Builds the runnable computation, consuming the prepared state.
    fn start(self: Box<Self>, decay: Decay, threads: u32) -> Box<dyn Computation>;
}

/// A prepared schedule that can be turned into a runnable [`Schedule`] once
/// `threads` is chosen.
pub(crate) trait IntoSchedule: Send {
    type Schedule: Schedule;

    fn rect(&self) -> Rect<usize>;
    /// See [`Startable::set_ring_factors`].
    fn set_ring_factors(&mut self, _factor: &dyn Fn(usize, usize) -> f32) {}
    fn into_schedule(self, threads: u32) -> Self::Schedule;
}

impl IntoSchedule for Monochrome {
    type Schedule = Monochrome;

    fn rect(&self) -> Rect<usize> {
        Schedule::rect(self)
    }

    fn into_schedule(self, threads: u32) -> Self::Schedule {
        self.with_threads(threads)
    }
}

/// Everything a computation needs before `decay` and `threads` are chosen.
pub(crate) struct Ready<B, W, C, P, X> {
    pub exec: X,
    pub board: B,
    pub walk: W,
    pub criterion: C,
    pub prepared: P,
}

impl<B, W, C, P, X> Startable for Ready<B, W, C, P, X>
where
    B: Board<Anchor = Anchor> + 'static,
    W: Walk + 'static,
    C: Criterion + 'static,
    P: IntoSchedule + 'static,
    X: ComputationExecutor<B, W, C, <P::Schedule as Schedule>::Plane> + Poison + 'static,
    Self: Send,
    string_art::Computation<B, W, C, P::Schedule, X>: Computation,
{
    fn rect(&self) -> Rect<usize> {
        self.prepared.rect()
    }

    fn set_ring_factors(&mut self, factor: &dyn Fn(usize, usize) -> f32) {
        self.prepared.set_ring_factors(factor);
    }

    fn start(self: Box<Self>, decay: Decay, threads: u32) -> Box<dyn Computation> {
        let schedule = self.prepared.into_schedule(threads);
        Box::new(string_art::Computation::new(
            self.exec,
            self.board,
            self.walk,
            self.criterion,
            schedule,
            decay,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use string_art::geometry::Point;
    use string_art::nails::{self, circular::Direction};

    fn segment() -> Segment<f32> {
        Segment::new(Point { x: 1., y: 2. }, Point { x: 3., y: 4. })
    }

    #[test]
    fn a_circular_step_keeps_its_nail_link_and_color() {
        let step = Step {
            layer: 0,
            anchor: Anchor {
                nail: 4095,
                link: Direction::COUNTER_CLOCK_WISE.into(),
            },
            segment: segment(),
        };
        let line = Line::from_step(step).unwrap();
        assert_eq!(line.nail, 4095);
        assert_eq!(line.color, 0);
        assert_eq!(Link(line.link), Link::from(Direction::COUNTER_CLOCK_WISE));
        assert_eq!(line.segment.end.y, 4.);
    }

    #[test]
    fn a_point_step_keeps_its_nail() {
        let step = Step {
            layer: 0,
            anchor: Anchor {
                nail: 7,
                link: Link::default(),
            },
            segment: segment(),
        };
        let line = Line::from_step(step).unwrap();
        assert_eq!((line.nail, line.color, line.link), (7, 0, 0));
    }

    #[test]
    fn the_legend_names_the_links_and_colors() {
        let circular = NailLegend::<nails::Circular>::new(vec![[0, 0, 0]]);
        let clockwise = Link::from(Direction::CLOCK_WISE);
        assert_eq!(
            circular.link(clockwise.0),
            Some(Direction::CLOCK_WISE.to_string())
        );
        assert!(circular.link(1).is_some());
        assert_eq!(circular.link(2), None);
        assert_eq!(circular.color(0), Some([0, 0, 0]));
        assert_eq!(circular.color(1), None);

        let point = NailLegend::<nails::Point>::new(Vec::new());
        assert_eq!(point.link(0), Some(String::new()));
        assert_eq!(point.link(1), None);
    }

    #[test]
    fn a_line_is_no_larger_than_a_core_step() {
        assert!(size_of::<Line>() <= size_of::<Step<Anchor>>());
    }
}
