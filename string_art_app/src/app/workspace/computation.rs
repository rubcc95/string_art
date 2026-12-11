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
    Black, Board, Criterion, Decay, Monochrome, Walk,
    computation::{ComputationExecutor, Step, StepError},
    geometry::{Rect, Segment},
    nails::{Anchor, Link, NailShape},
};

use crate::exec::GpuiExec;

/// One thread of the work, with the types of its computation reduced to
/// indices.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    /// Endpoints, in computation pixels.
    pub segment: Segment<f32>,
    /// Nail the thread starts from (`Anchor::idx`).
    #[allow(dead_code)] // Part of the result; read once it is exported.
    pub nail: u32,
    /// Position of the layer; see [`LineLegend::color`].
    #[allow(dead_code)] // Part of the result; read once it is exported.
    pub color: u16,
    /// Link of the nail the thread leaves by (`Anchor::link`); see
    /// [`LineLegend::link`].
    #[allow(dead_code)] // Part of the result; read once it is exported.
    pub link: u8,
}

impl Line {
    /// Reduces a core step. Fails if an index does not fit; with the nails
    /// and layers of the app (at most 4096 nails, one color) it cannot.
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
pub(crate) trait LineLegend: Send + Sync {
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
pub(crate) struct NailLegend<N> {
    #[allow(dead_code)] // Read once the result is exported.
    colors: Vec<[u8; 3]>,
    nails: PhantomData<fn() -> N>,
}

impl<N> NailLegend<N> {
    pub(crate) fn new(colors: Vec<[u8; 3]>) -> Self {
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

/// A computation the app can run, whatever its nails, walker and criterion.
///
/// `Send` because the driver moves it to a background task.
pub(crate) trait Computation: Send {
    /// Computes the next line. `None` once the schedule is over.
    fn step(&mut self) -> Option<Result<Line, StepError>>;

    /// Lines left.
    fn len(&self) -> usize;

    /// Size of the weight map, in computation pixels.
    fn rect(&self) -> Rect<usize>;

    /// Whether a batch of the executor panicked.
    fn is_poisoned(&self) -> bool;

    fn set_decay(&mut self, decay: Decay);

    /// Number of lines the schedule yields from now on.
    fn set_threads(&mut self, threads: u32);
}

impl<B, W, C, X> Computation for string_art::Computation<B, W, C, Monochrome, X, Black>
where
    B: Board<Anchor = Anchor>,
    X: ComputationExecutor<B, W, C> + Poison,
    W: Walk,
    C: Criterion,
    Self: Send,
{
    fn step(&mut self) -> Option<Result<Line, StepError>> {
        Iterator::next(self).map(|step| step.and_then(Line::from_step))
    }

    fn len(&self) -> usize {
        self.remaining().unwrap_or(0)
    }

    fn rect(&self) -> Rect<usize> {
        string_art::Computation::rect(self)
    }

    fn is_poisoned(&self) -> bool {
        self.exec().is_poisoned()
    }

    fn set_decay(&mut self, decay: Decay) {
        string_art::Computation::set_decay(self, decay);
    }

    fn set_threads(&mut self, threads: u32) {
        self.schedule_mut().set_threads(threads);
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
