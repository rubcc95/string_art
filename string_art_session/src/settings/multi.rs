//! What only a work of several threads has.

use crate::units::UnitSystem;

use super::{DitherSpace, ThreadStyle};

/// Most threads of a palette.
pub const MAX_THREADS: usize = 8;

/// Colors to start from: the first ones make the default palette.
pub const COLORS: [[u8; 3]; 12] = [
    [0, 0, 0],
    [255, 255, 255],
    [215, 25, 32],
    [255, 205, 0],
    [0, 82, 165],
    [255, 125, 0],
    [0, 135, 70],
    [120, 72, 40],
    [225, 175, 130],
    [90, 185, 235],
    [240, 130, 170],
    [105, 45, 135],
];
const DEFAULT_THREADS: usize = 5;
const DEFAULT_MIX: f32 = 0.5;
const DEFAULT_SOFTNESS: f32 = 0.05;

/// One thread of the palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadSettings {
    pub color: [u8; 3],
    pub style: ThreadStyle,
}

/// The settings of a work of several threads.
#[derive(Clone, Copy, Debug)]
pub struct Multi {
    /// Color of the board, which costs no threads.
    pub board: [u8; 3],
    /// Concentric rings drawn one after the other, from the edge to the
    /// center. One draws the whole board at once.
    pub rings: u8,
    /// Where the dithering chooses the color of every pixel.
    pub dither_space: DitherSpace,
    /// What decides where the threads go: 0, the dithering alone; 1, the
    /// closeness of the image to every color alone; between, a blend.
    pub mix: f32,
    /// Softness (tau) of that closeness, in OkLab distance: the higher, the
    /// more colors share a pixel.
    pub softness: f32,
    /// Only the first `len` count.
    threads: [ThreadSettings; MAX_THREADS],
    len: usize,
    /// The thread the form edits.
    selected: usize,
}

impl PartialEq for Multi {
    fn eq(&self, other: &Self) -> bool {
        let key = |m: &Self| {
            let weights = (m.dither_space, m.mix, m.softness);
            (m.board, m.rings, m.selected, weights)
        };
        key(self) == key(other) && self.threads() == other.threads()
    }
}

impl Multi {
    pub(super) fn new(units: UnitSystem) -> Self {
        let style = ThreadStyle::new(units);
        Self {
            board: [255; 3],
            rings: 1,
            dither_space: DitherSpace::default(),
            mix: DEFAULT_MIX,
            softness: DEFAULT_SOFTNESS,
            threads: std::array::from_fn(|i| ThreadSettings {
                color: COLORS[i],
                style,
            }),
            len: DEFAULT_THREADS,
            selected: 0,
        }
    }

    /// The palette. Never empty.
    pub fn threads(&self) -> &[ThreadSettings] {
        &self.threads[..self.len]
    }

    /// Position of the thread the form edits.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The thread the form edits.
    pub fn thread(&self) -> &ThreadSettings {
        &self.threads[self.selected]
    }

    pub fn thread_mut(&mut self) -> &mut ThreadSettings {
        &mut self.threads[self.selected]
    }

    pub fn select(&mut self, thread: usize) {
        self.selected = thread.min(self.len - 1);
    }

    /// Whether the softness counts: the dithering alone has none.
    pub fn uses_softness(&self) -> bool {
        self.mix > 0.
    }

    /// The same settings whatever thread is selected, and whatever softness
    /// is set if it does not count.
    pub(super) fn structural(self) -> Self {
        Self {
            selected: 0,
            softness: if self.uses_softness() {
                self.softness
            } else {
                0.
            },
            ..self
        }
    }

    pub fn can_add(&self) -> bool {
        self.len < MAX_THREADS
    }

    /// Adds a thread like the selected one, of a color the palette does not
    /// have, and selects it.
    pub fn add(&mut self) {
        if !self.can_add() {
            return;
        }
        let used = |color| self.threads().iter().any(|thread| thread.color == color);
        let thread = ThreadSettings {
            // There are more colors than threads fit.
            color: COLORS.into_iter().find(|&c| !used(c)).unwrap_or_default(),
            style: self.thread().style,
        };
        self.threads[self.len] = thread;
        self.selected = self.len;
        self.len += 1;
    }

    /// Replaces the palette with `colors`, up to [`MAX_THREADS`]. The colors it
    /// already had keep their style; the rest take the one of the selected
    /// thread. Nothing changes without colors.
    pub fn set_colors(&mut self, colors: &[[u8; 3]]) {
        if colors.is_empty() {
            return;
        }
        let before = *self;
        self.len = colors.len().min(MAX_THREADS);
        for (thread, &color) in self.threads.iter_mut().zip(colors) {
            let same = before.threads().iter().find(|t| t.color == color);
            let style = same.unwrap_or(before.thread()).style;
            *thread = ThreadSettings { color, style };
        }
        self.selected = 0;
    }

    pub fn can_remove(&self) -> bool {
        self.len > 1
    }

    /// Removes the selected thread, unless it is the last one.
    pub fn remove(&mut self) {
        if !self.can_remove() {
            return;
        }
        self.threads[self.selected..self.len].rotate_left(1);
        self.len -= 1;
        self.select(self.selected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors(multi: &Multi) -> Vec<[u8; 3]> {
        multi.threads().iter().map(|t| t.color).collect()
    }

    #[test]
    fn threads_are_added_with_new_colors_until_it_is_full() {
        let mut multi = Multi::new(UnitSystem::Metric);
        multi.thread_mut().style.opacity = 0.5;
        while multi.can_add() {
            multi.add();
            assert_eq!(multi.selected(), multi.threads().len() - 1);
            assert_eq!(multi.thread().style.opacity, 0.5);
        }
        multi.add();
        let mut colors = colors(&multi);
        assert_eq!(colors.len(), MAX_THREADS);
        colors.sort();
        colors.dedup();
        assert_eq!(colors.len(), MAX_THREADS);
    }

    #[test]
    fn the_selected_thread_is_removed_but_never_the_last_one() {
        let mut multi = Multi::new(UnitSystem::Metric);
        multi.select(1);
        multi.remove();
        assert_eq!(colors(&multi), [COLORS[0], COLORS[2], COLORS[3], COLORS[4]]);
        assert_eq!(multi.thread().color, COLORS[2]);
        multi.select(99);
        for _ in 0..10 {
            multi.remove();
            assert!(multi.selected() < multi.threads().len());
        }
        assert_eq!(colors(&multi), [COLORS[0]]);
    }

    #[test]
    fn new_colors_keep_the_style_of_the_ones_that_stay() {
        let mut multi = Multi::new(UnitSystem::Metric);
        multi.select(1);
        multi.thread_mut().style.opacity = 0.5;
        multi.select(2);
        multi.thread_mut().style.opacity = 0.7;
        multi.set_colors(&[]);
        assert_eq!(multi.selected(), 2);
        multi.set_colors(&[[1, 2, 3], COLORS[1], COLORS[0]]);
        assert_eq!(colors(&multi), [[1, 2, 3], COLORS[1], COLORS[0]]);
        let opacities: Vec<f32> = multi.threads().iter().map(|t| t.style.opacity).collect();
        assert_eq!(opacities, [0.7, 0.5, 1.]);
        assert_eq!(multi.selected(), 0);
    }

    #[test]
    fn removed_threads_do_not_count() {
        let before = Multi::new(UnitSystem::Metric);
        let mut multi = before;
        multi.add();
        multi.thread_mut().color = [1, 2, 3];
        multi.remove();
        multi.select(before.selected());
        assert_eq!(multi, before);
    }
}
