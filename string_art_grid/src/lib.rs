use std::mem::MaybeUninit;
use std::ops::Deref;
use std::ptr::NonNull;
use string_art_geometry::{Point, Rect};

#[derive(Debug)]
pub struct Grid<T> {
    rect: Rect<usize>,
    ptr: NonNull<T>,
}

impl<T: Clone> Clone for Grid<T> {
    fn clone(&self) -> Self {
        let cloned: Box<[T]> = self.buffer().into();
        unsafe { Self::from_raw(cloned, self.rect) }
    }
}

impl<T> Deref for Grid<T> {
    type Target = Rect<usize>;

    fn deref(&self) -> &Self::Target {
        &self.rect
    }
}

impl<T> Grid<T> {
    pub unsafe fn from_raw(pixels: Box<[T]>, rect: Rect<usize>) -> Self {
        // SAFETY: `Box::into_raw` is always non-null and properly aligned
        // (including empty/ZST slices).
        let ptr = unsafe { NonNull::new_unchecked(Box::into_raw(pixels).cast::<T>()) };
        Self { rect, ptr }
    }

    pub fn new(mut builder: impl FnMut(Point<usize>) -> T, rect: Rect<usize>) -> Self {
        let cap = rect.width * rect.height;
        let mut pixels = Box::new_uninit_slice(cap);
        let mut ptr = pixels.as_mut_ptr();
        unsafe {
            for x in 0..rect.width {
                for y in 0..rect.height {
                    let p = Point { x, y };
                    ptr.write(MaybeUninit::new(builder(p)));
                    ptr = ptr.add(1);
                }
            }
            Self::from_raw(pixels.assume_init(), rect)
        }
    }

    pub fn area(&self) -> usize {
        self.width * self.height
    }

    pub fn buffer(&self) -> &[T] {
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.area()) }
    }

    pub fn buffer_mut(&mut self) -> &mut [T] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.area()) }
    }

    pub fn get(&self, index: impl Index) -> Option<&T> {
        index.get(self)
    }

    pub fn get_mut(&mut self, index: impl Index) -> Option<&mut T> {
        index.get_mut(self)
    }

    pub unsafe fn get_unchecked(&self, index: impl Index) -> &T {
        unsafe { index.get_unchecked(self) }
    }

    pub unsafe fn get_unchecked_mut(&mut self, index: impl Index) -> &mut T {
        unsafe { index.get_unchecked_mut(self) }
    }

    pub fn rect(&self) -> &Rect<usize> {
        &self.rect
    }
}

unsafe impl<T: Send> Send for Grid<T> {}

unsafe impl<T: Sync> Sync for Grid<T> {}

impl<T> Drop for Grid<T> {
    fn drop(&mut self) {
        unsafe {
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                self.ptr.as_ptr(),
                self.area(),
            )));
        }
    }
}

pub trait Index {
    fn get<T>(self, grid: &Grid<T>) -> Option<&T>;

    fn get_mut<T>(self, grid: &mut Grid<T>) -> Option<&mut T>;

    unsafe fn get_unchecked<T>(self, grid: &Grid<T>) -> &T;

    unsafe fn get_unchecked_mut<T>(self, grid: &mut Grid<T>) -> &mut T;
}

impl Index for usize {
    fn get<T>(self, grid: &Grid<T>) -> Option<&T> {
        grid.buffer().get(self)
    }

    fn get_mut<T>(self, grid: &mut Grid<T>) -> Option<&mut T> {
        grid.buffer_mut().get_mut(self)
    }

    unsafe fn get_unchecked<T>(self, grid: &Grid<T>) -> &T {
        unsafe { &*grid.ptr.as_ptr().add(self) }
    }

    unsafe fn get_unchecked_mut<T>(self, grid: &mut Grid<T>) -> &mut T {
        unsafe { &mut *grid.ptr.as_ptr().add(self) }
    }
}

impl Index for Point<usize> {
    fn get<T>(self, grid: &Grid<T>) -> Option<&T> {
        grid.index_of(self)
            .map(|index| unsafe { index.get_unchecked(grid) })
    }

    fn get_mut<T>(self, grid: &mut Grid<T>) -> Option<&mut T> {
        grid.index_of(self)
            .map(|index| unsafe { index.get_unchecked_mut(grid) })
    }

    unsafe fn get_unchecked<T>(self, grid: &Grid<T>) -> &T {
        unsafe { grid.index_of_unchecked(self).get_unchecked(grid) }
    }

    unsafe fn get_unchecked_mut<T>(self, grid: &mut Grid<T>) -> &mut T {
        unsafe { grid.index_of_unchecked(self).get_unchecked_mut(grid) }
    }
}
