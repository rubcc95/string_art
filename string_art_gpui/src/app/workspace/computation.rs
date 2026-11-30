//! Object-safe view of a [`string_art::Computation`].
//!
//! The nails, the pixel walker and the selection criterion are type parameters
//! of the core computation, so every combination the settings allow is a
//! different type. The app keeps them behind `Box<dyn Computation>`: one
//! virtual call per step, while the search loop inside each step stays
//! monomorphized.
//!
//! The core step is generic too: its color is the pipeline's index and its
//! anchor carries the link type of the nails. Both are plain indices for the
//! core (`Pipeline::Index: Into<usize>`, `Anchor::idx`, `Link: Into<usize>`),
//! so each step leaves the computation as a [`Line`] of indices, `Copy` and no
//! larger than the typed step. What the indices mean (the name of each link,
//! the RGB of each color) is answered by a [`LineLegend`], built where the
//! types are known.
//!
//! The executor only has to say whether a batch panicked ([`Poison`]); whether
//! it needs `Send`/`Sync` on the work is checked by the core bound.

use std::fmt::Display;
use std::marker::PhantomData;

use string_art::{
    Board, Decay, Monocolor, PixelWalk,
    computation::{ComputationExecutor, StepError},
    criterion::Criterion,
    geometry::{Rect, Segment},
    nails::{self, Anchor},
};

use crate::exec::GpuiExec;

/// The pipeline of a computation of the app, for nails linked by `L`.
pub(crate) type Pipe<L> = Monocolor<Anchor<L>>;

/// One thread of the work, with the types of its computation reduced to
/// indices.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    /// Endpoints, in computation pixels.
    pub segment: Segment<f32>,
    /// Nail the thread starts from (`Anchor::idx`).
    #[allow(dead_code)] // Part of the result; read once it is exported.
    pub nail: u32,
    /// Position of the color map (`Pipeline::Index`); see
    /// [`LineLegend::color`].
    #[allow(dead_code)] // Part of the result; read once it is exported.
    pub color: u16,
    /// Link of the nail the thread leaves by (`Anchor::link`); see
    /// [`LineLegend::link`].
    #[allow(dead_code)] // Part of the result; read once it is exported.
    pub link: u8,
}

impl Line {
    /// Reduces a core step. Fails if an index does not fit; with the nails
    /// and pipelines of the app (at most 4096 nails, two links, one color) it
    /// cannot.
    fn from_step<P, L>(step: string_art::computation::Step<P>) -> Result<Self, StepError>
    where
        P: string_art::computation::Pipeline<Anchor = Anchor<L>>,
        L: Into<usize>,
    {
        let color: usize = step.color.into();
        let link: usize = step.anchor.link.into();
        Ok(Self {
            segment: step.segment,
            nail: u32::try_from(step.anchor.idx).map_err(|_| StepError)?,
            color: u16::try_from(color).map_err(|_| StepError)?,
            link: u8::try_from(link).map_err(|_| StepError)?,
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

    /// RGB of the color map [`Line::color`]. `None` if there is no such map.
    #[allow(dead_code)] // Read once the result is exported.
    fn color(&self, color: u16) -> Option<[u8; 3]>;
}

/// The legend of a computation on nails `N`: the links come from the type,
/// the colors from its color maps.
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

impl<N> LineLegend for NailLegend<N>
where
    N: nails::Builder,
    N::Link: Display,
{
    fn link(&self, link: u8) -> Option<String> {
        N::LINKS
            .into_iter()
            .nth(usize::from(link))
            .map(|link| link.to_string())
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
    /// Computes the next line. `None` once the pipeline is over.
    fn step(&mut self) -> Option<Result<Line, StepError>>;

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

impl<B, L, X, W, C> Computation for string_art::Computation<B, Pipe<L>, X, W, C>
where
    L: Clone + Default + Into<usize>,
    B: Board<Anchor = Anchor<L>>,
    X: ComputationExecutor<B, Pipe<L>, W, C> + Poison,
    W: PixelWalk,
    C: Criterion,
    Self: Send,
{
    fn step(&mut self) -> Option<Result<Line, StepError>> {
        Iterator::next(self).map(|step| step.and_then(Line::from_step))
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

#[cfg(test)]
mod tests {
    use super::*;
    use string_art::computation::Step;
    use string_art::geometry::Point;
    use string_art::nails::{self, Builder, circular::Direction};

    fn segment() -> Segment<f32> {
        Segment::new(Point { x: 1., y: 2. }, Point { x: 3., y: 4. })
    }

    /// The color index of a `Monocolor` step: its only item.
    fn color<L: Clone + Default>() -> <Pipe<L> as Iterator>::Item {
        Pipe::<L>::new(Anchor::default(), Vec::new(), 1)
            .next()
            .expect("one thread")
    }

    #[test]
    fn a_circular_step_keeps_its_nail_link_and_color() {
        let step: Step<Pipe<Direction>> = Step {
            color: color::<Direction>(),
            anchor: Anchor {
                idx: 4095,
                link: Direction::COUNTER_CLOCK_WISE,
            },
            segment: segment(),
        };
        let line = Line::from_step(step).unwrap();
        assert_eq!(line.nail, 4095);
        assert_eq!(line.color, 0);
        assert_eq!(
            usize::from(line.link),
            usize::from(Direction::COUNTER_CLOCK_WISE)
        );
        assert_eq!(line.segment.end.y, 4.);
    }

    #[test]
    fn a_point_step_keeps_its_nail() {
        type Link = <nails::Point as Builder>::Link;
        let step: Step<Pipe<Link>> = Step {
            color: color::<Link>(),
            anchor: Anchor {
                idx: 7,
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
        let clockwise = Direction::CLOCK_WISE;
        assert_eq!(
            circular.link(usize::from(clockwise) as u8),
            Some(clockwise.to_string())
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
    fn a_line_is_no_larger_than_a_typed_step() {
        assert!(size_of::<Line>() <= size_of::<Step<Pipe<<nails::Point as Builder>::Link>>>());
        assert!(size_of::<Line>() <= size_of::<Step<Pipe<Direction>>>());
    }
}
