use crate::{Point, Segment};
use num_traits::*;
use std::ops::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rect<T> {
    pub height: T,
    pub width: T,
}

impl<T> Rect<T> {
    pub fn new(height: T, width: T) -> Self {
        Self { height, width }
    }
}

impl<T> From<Point<T>> for Rect<T> {
    fn from(point: Point<T>) -> Self {
        Self {
            height: point.y,
            width: point.x,
        }
    }
}

impl<T> From<Rect<T>> for Point<T> {
    fn from(value: Rect<T>) -> Self {
        Self {
            x: value.width,
            y: value.height,
        }
    }
}

impl<S: NumCast> Rect<S> {
    pub fn cast<I: NumCast>(self) -> Option<Rect<I>> {
        cast(self.width).and_then(|width| cast(self.height).map(|height| Rect { width, height }))
    }
}

impl<S> Rect<S> {
    pub fn as_<I: Copy + 'static>(self) -> Rect<I>
    where
        S: AsPrimitive<I>,
    {
        Rect {
            width: self.width.as_(),
            height: self.height.as_(),
        }
    }
}

impl<T: Mul + Clone> Rect<T> {
    pub fn area(&self) -> T::Output {
        self.width.clone() * self.height.clone()
    }
}

impl<T: NumCast + Unsigned + PartialOrd + Copy> Rect<T> {
    pub fn index_of(&self, point: Point<T>) -> Option<T> {
        if point.x < self.width && point.y < self.height {
            Some(point.y * self.width + point.x)
        } else {
            None
        }
    }

    pub unsafe fn index_of_unchecked(&self, point: Point<T>) -> T {
        point.y * self.width + point.x
    }
}

impl Rect<usize> {
    /// Visits the flat indexes of the pixels crossed by `segment`.
    ///
    /// Uses the integer Bresenham line: the start is included, the end is
    /// excluded, and out-of-bounds pixels are dropped. When the segment's
    /// bounding box is fully inside, the per-pixel bounds test is skipped.
    #[inline(always)]
    pub fn for_each_pixel_index_in_segment(
        &self,
        segment: &Segment<f32>,
        mut visit: impl FnMut(usize),
    ) {
        let width = self.width as i64;
        let height = self.height as i64;

        let x0 = segment.start.x.floor() as i64;
        let y0 = segment.start.y.floor() as i64;
        let x1 = segment.end.x.floor() as i64;
        let y1 = segment.end.y.floor() as i64;

        let dx = x1 - x0;
        let dy = y1 - y0;
        let step_x = dx.signum();
        let step_y = dy.signum();

        // Major axis: the one with the largest absolute delta. Ties go to x.
        let (major_count, minor_count, major, minor) = if dx.abs() >= dy.abs() {
            (dx.abs(), dy.abs(), (step_x, 0), (0, step_y))
        } else {
            (dy.abs(), dx.abs(), (0, step_y), (step_x, 0))
        };

        let inside =
            x0.min(x1) >= 0 && y0.min(y1) >= 0 && x0.max(x1) < width && y0.max(y1) < height;

        let mut diff = minor_count - major_count;

        if inside {
            // The index advances directly: this is the hottest loop of the
            // search and it does not need `x` and `y` apart.
            let mut index = y0 * width + x0;
            let major_step = major.1 * width + major.0;
            let minor_step = minor.1 * width + minor.0;
            for _ in 0..major_count {
                visit(index as usize);
                if diff >= 0 {
                    index += minor_step;
                    diff -= major_count;
                }
                diff += minor_count;
                index += major_step;
            }
        } else {
            let (mut x, mut y) = (x0, y0);
            for _ in 0..major_count {
                if x >= 0 && y >= 0 && x < width && y < height {
                    visit((y * width + x) as usize);
                }
                if diff >= 0 {
                    x += minor.0;
                    y += minor.1;
                    diff -= major_count;
                }
                diff += minor_count;
                x += major.0;
                y += major.1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point;

    /// The pixels of a segment inside the rectangle, with `x` and `y` apart.
    fn reference(width: i64, (x0, y0): (i64, i64), (x1, y1): (i64, i64)) -> Vec<usize> {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let (major, minor) = (dx.abs().max(dy.abs()), dx.abs().min(dy.abs()));
        let (mut x, mut y, mut diff) = (x0, y0, minor - major);
        let mut pixels = Vec::new();
        for _ in 0..major {
            pixels.push((y * width + x) as usize);
            let both = diff >= 0;
            if both || dx.abs() >= dy.abs() {
                x += dx.signum();
            }
            if both || dx.abs() < dy.abs() {
                y += dy.signum();
            }
            diff += minor - if both { major } else { 0 };
        }
        pixels
    }

    #[test]
    fn walks_the_pixels_of_every_segment_inside() {
        let (width, height) = (9, 6);
        let rect = Rect {
            width: width as usize,
            height: height as usize,
        };
        let points = || (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let point = |(x, y): (i64, i64)| Point {
            x: x as f32 + 0.5,
            y: y as f32 + 0.5,
        };
        for from in points() {
            for to in points() {
                let segment = Segment {
                    start: point(from),
                    end: point(to),
                };
                let mut pixels = Vec::new();
                rect.for_each_pixel_index_in_segment(&segment, |index| pixels.push(index));
                assert_eq!(pixels, reference(width, from, to), "{from:?} -> {to:?}");
            }
        }
    }
}
