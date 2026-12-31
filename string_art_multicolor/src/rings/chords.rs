//! Mean length a segment of each phase runs in each ring.

use string_art_core::geometry::{Rect, Segment};

use super::layout::OUTSIDE;

/// Most segments [`sample`] picks. The mean lengths settle long before.
const MAX_SAMPLE: usize = 1 << 15;

/// Positions of the segments to measure out of `len`: all of them, or
/// [`MAX_SAMPLE`] spread evenly.
///
/// The multiples of the golden ratio fall evenly in `[0, 1)` and never line up
/// with the order of the segments (by nail, then by link), as a fixed stride
/// could.
pub(crate) fn sample(len: usize) -> impl Iterator<Item = usize> {
    const GOLDEN: u64 = 0x9e37_79b9_7f4a_7c15;
    let all = len <= MAX_SAMPLE;
    (0..len.min(MAX_SAMPLE)).map(move |i| {
        if all {
            return i;
        }
        let fraction = (i as u64).wrapping_mul(GOLDEN);
        ((u128::from(fraction) * len as u128) >> 64) as usize
    })
}

/// Walks `segments` over `ring_of` and returns a flat row-major matrix of
/// size `count * count`, indexed as `lengths[phase * count + ring]`: the mean
/// length, in pixels, a segment of each phase runs in each ring.
///
/// A segment belongs to the phase of the deepest ring it touches; segments that
/// never cross the board are ignored.
pub(crate) fn chord_lengths<'a>(
    rect: Rect<usize>,
    ring_of: &[u8],
    count: u8,
    segments: impl IntoIterator<Item = &'a Segment<f32>>,
) -> Vec<f64> {
    let n = usize::from(count);
    let mut counts = vec![0u32; n];
    let mut lengths = vec![0f64; n * n];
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
        let Some(deepest) = counts.iter().rposition(|&c| c > 0) else {
            continue;
        };
        per_phase[deepest] += 1;

        // A line of pixels has fewer pixels than length (a diagonal of
        // length 141 has 100): each pixel stands for its share of it.
        let (dx, dy) = (
            segment.end.x - segment.start.x,
            segment.end.y - segment.start.y,
        );
        let per_pixel = f64::from((dx * dx + dy * dy).sqrt()) / f64::from(visited);
        let row = &mut lengths[deepest * n..(deepest + 1) * n];
        for (ring, c) in counts.iter_mut().enumerate() {
            if *c > 0 {
                row[ring] += f64::from(*c) * per_pixel;
                *c = 0;
            }
        }
    }

    for (k, &segs) in per_phase.iter().enumerate() {
        if segs > 0 {
            let inverse = 1. / segs as f64;
            lengths[k * n..(k + 1) * n]
                .iter_mut()
                .for_each(|v| *v *= inverse);
        }
    }
    lengths
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rings::layout::layout;
    use string_art_core::geometry::{Point, Rect};

    fn circle_layout(side: usize, n: u8) -> (Rect<usize>, std::sync::Arc<[u8]>) {
        let rect = Rect::new(side, side);
        let r = side as f32 / 2.;
        let (ring_of, _) = layout(rect, n, |p| {
            let (dx, dy) = (p.x - r, p.y - r);
            dx * dx + dy * dy <= r * r
        });
        (rect, ring_of)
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
        let n = 5usize;
        let (rect, ring_of) = circle_layout(side, n as u8);
        let lengths = chord_lengths(rect, &ring_of, n as u8, &chords(side, 60));
        for k in 0..n {
            let row = &lengths[k * n..(k + 1) * n];
            assert!(row[..=k].iter().any(|&v| v > 0.), "phase {k} is empty");
            assert!(row[k + 1..].iter().all(|&v| v == 0.));
        }
    }

    #[test]
    fn the_sample_is_spread_evenly() {
        assert!(sample(1000).eq(0..1000));
        let len = 1_000_003;
        let mut picked: Vec<usize> = sample(len).collect();
        picked.sort_unstable();
        assert_eq!(picked.len(), MAX_SAMPLE);
        let gap = len / MAX_SAMPLE;
        assert!(picked[0] < 3 * gap && picked[MAX_SAMPLE - 1] > len - 3 * gap);
        assert!(
            picked
                .windows(2)
                .all(|w| w[0] < w[1] && w[1] - w[0] < 3 * gap)
        );
    }

    #[test]
    fn inner_phases_are_longer() {
        let side = 100;
        let n = 4usize;
        let (rect, ring_of) = circle_layout(side, n as u8);
        let lengths = chord_lengths(rect, &ring_of, n as u8, &chords(side, 60));
        let total = |k: usize| lengths[k * n..(k + 1) * n].iter().sum::<f64>();
        for k in 1..n {
            assert!(total(k) > total(k - 1), "{lengths:?}");
        }
    }

    #[test]
    fn segments_off_the_board_are_ignored() {
        let rect = Rect::new(10, 10);
        let (ring_of, _) = layout(rect, 2, |p| p.x < 5.);
        let off = Segment {
            start: Point::new(7., 1.),
            end: Point::new(7., 9.),
        };
        let lengths = chord_lengths(rect, &ring_of, 2, [&off]);
        assert!(lengths.iter().all(|&v| v == 0.));
    }
}
