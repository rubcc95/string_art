//! Phase of every segment of the board, and how much of it falls in each ring.

use string_art_core::geometry::Segment;

use super::layout::{Layout, OUTSIDE};

/// What one pass over the segments of a board measures.
#[derive(Clone, Debug)]
pub struct ChordStats {
    /// Phase of every segment, by index: the deepest ring it touches.
    /// [`OUTSIDE`] for the ones that never cross the board.
    phase: Vec<u8>,
    /// Segments of every phase.
    segments: Vec<u64>,
    /// Mean length, in pixels, a segment of each phase runs in each ring, as
    /// `[phase][ring]`.
    length: Vec<Vec<f64>>,
    /// Mean share of its length (on the board) a segment of each phase has in
    /// each ring, as `[phase][ring]`. Every row with segments sums to one.
    share: Vec<Vec<f64>>,
}

impl ChordStats {
    /// Walks every segment over `layout`, with the same pixels the
    /// computation visits. `segments` must come in index order.
    pub fn new<'a>(layout: &Layout, segments: impl IntoIterator<Item = &'a Segment<f32>>) -> Self {
        let n = usize::from(layout.count());
        let ring_of = layout.ring_of();
        let rect = layout.rect();

        let mut phase = Vec::new();
        let mut counts = vec![0u32; n];
        let mut length = vec![vec![0f64; n]; n];
        let mut share = vec![vec![0f64; n]; n];
        let mut per_phase = vec![0u64; n];

        for segment in segments {
            let mut visited = 0u32;
            rect.for_each_pixel_index_in_segment(segment, |index| {
                visited += 1;
                let ring = ring_of[index];
                if ring != OUTSIDE {
                    counts[usize::from(ring)] += 1;
                }
            });
            let on_board: u32 = counts.iter().sum();
            let Some(deepest) = counts.iter().rposition(|&c| c > 0) else {
                phase.push(OUTSIDE);
                continue;
            };
            phase.push(deepest as u8);
            per_phase[deepest] += 1;

            // A line of pixels has fewer pixels than length (a diagonal of
            // length 141 has 100): each pixel stands for its share of it.
            let (dx, dy) = (
                segment.end.x - segment.start.x,
                segment.end.y - segment.start.y,
            );
            let per_pixel = f64::from((dx * dx + dy * dy).sqrt()) / f64::from(visited);
            for (ring, count) in counts.iter_mut().enumerate() {
                if *count > 0 {
                    length[deepest][ring] += f64::from(*count) * per_pixel;
                    share[deepest][ring] += f64::from(*count) / f64::from(on_board);
                    *count = 0;
                }
            }
        }

        for (k, &segments) in per_phase.iter().enumerate() {
            if segments > 0 {
                let inverse = 1. / segments as f64;
                length[k].iter_mut().for_each(|v| *v *= inverse);
                share[k].iter_mut().for_each(|v| *v *= inverse);
            }
        }
        Self {
            phase,
            segments: per_phase,
            length,
            share,
        }
    }

    /// Phase of every segment, by index ([`OUTSIDE`] if it never crosses the
    /// board).
    pub fn phases(&self) -> &[u8] {
        &self.phase
    }

    /// Segments in every phase.
    pub fn segments(&self) -> &[u64] {
        &self.segments
    }

    /// Mean length in pixels of a segment of `phase` inside `ring`.
    pub fn length(&self, phase: usize, ring: usize) -> f64 {
        self.length[phase][ring]
    }

    /// Mean lengths, as `[phase][ring]`.
    pub fn lengths(&self) -> &[Vec<f64>] {
        &self.length
    }

    /// Mean shares of length, as `[phase][ring]`.
    pub fn shares(&self) -> &[Vec<f64>] {
        &self.share
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use string_art_core::geometry::{Point, Rect};

    fn circle_layout(side: usize, n: u8) -> Layout {
        let r = side as f32 / 2.;
        Layout::new(Rect::new(side, side), n, |p| {
            let (dx, dy) = (p.x - r, p.y - r);
            dx * dx + dy * dy <= r * r
        })
    }

    /// Chords of a circle between `nails` points on its border.
    fn chords(side: usize, nails: usize) -> Vec<Segment<f32>> {
        let r = side as f32 / 2. - 0.01;
        let c = side as f32 / 2.;
        let point = |i: usize| {
            let a = std::f32::consts::TAU * i as f32 / nails as f32;
            Point::new(c + r * a.cos(), c + r * a.sin())
        };
        let mut out = Vec::new();
        for i in 0..nails {
            for j in i + 1..nails {
                out.push(Segment {
                    start: point(i),
                    end: point(j),
                });
            }
        }
        out
    }

    #[test]
    fn no_segment_enters_a_deeper_ring() {
        let side = 100;
        let layout = circle_layout(side, 5);
        let segments = chords(side, 60);
        let stats = ChordStats::new(&layout, &segments);
        for (segment, &phase) in segments.iter().zip(stats.phases()) {
            layout.rect().for_each_pixel_index_in_segment(segment, |i| {
                let ring = layout.ring_of()[i];
                assert!(ring == OUTSIDE || ring <= phase);
            });
        }
        // Every phase has segments, and every row of shares sums to one.
        for (k, &count) in stats.segments().iter().enumerate() {
            assert!(count > 0, "phase {k} is empty");
            let sum: f64 = stats.shares()[k].iter().sum();
            assert!((sum - 1.).abs() < 1e-9, "{sum}");
            assert!(stats.shares()[k][k + 1..].iter().all(|&v| v == 0.));
        }
    }

    #[test]
    fn inner_phases_are_longer() {
        let side = 100;
        let layout = circle_layout(side, 4);
        let stats = ChordStats::new(&layout, &chords(side, 60));
        let total = |k: usize| stats.lengths()[k].iter().sum::<f64>();
        for k in 1..4 {
            assert!(total(k) > total(k - 1), "{:?}", stats.lengths());
        }
    }

    #[test]
    fn segments_off_the_board_have_no_phase() {
        let layout = Layout::new(Rect::new(10, 10), 2, |p| p.x < 5.);
        let off = Segment {
            start: Point::new(7., 1.),
            end: Point::new(7., 9.),
        };
        let stats = ChordStats::new(&layout, [&off]);
        assert_eq!(stats.phases(), [OUTSIDE]);
    }
}
