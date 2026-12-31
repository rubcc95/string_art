//! What only a work of several threads has.

use crate::units::UnitSystem;

use super::ThreadStyle;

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
    /// Only the first `len` count.
    threads: [ThreadSettings; MAX_THREADS],
    len: usize,
    /// The thread the form edits.
    selected: usize,
}

impl PartialEq for Multi {
    fn eq(&self, other: &Self) -> bool {
        let key = |m: &Self| (m.board, m.rings, m.selected);
        key(self) == key(other) && self.threads() == other.threads()
    }
}

impl Multi {
    pub(super) fn new(units: UnitSystem) -> Self {
        let style = ThreadStyle::new(units);
        Self {
            board: [255; 3],
            rings: 1,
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

    /// The same settings whatever thread is selected.
    pub(super) fn unselected(self) -> Self {
        Self {
            selected: 0,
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
