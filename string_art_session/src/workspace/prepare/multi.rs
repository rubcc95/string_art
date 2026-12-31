//! From the prepared image to the schedule of several threads.

use string_art::color::Image;
use string_art::geometry::Rect;
use string_art::multicolor::dither;
use string_art::multicolor::space::{OkLab, Srgb};
use string_art::multicolor::weighting::{Dithered, Mix, Soft};
use string_art::{
    ActiveLayer, Board, Frac, Multicolor, MulticolorSchedule, RingPlane, Schedule, Thread,
};

use crate::settings::Settings;

use super::super::computation::IntoSchedule;

/// Softness of the closeness to every color, half of the weight of a pixel. The
/// other half goes to the color the dithering gave it.
const SOFTNESS: f32 = 0.05;

/// The threads of `settings` for `image`.
pub fn multicolor<B: Board>(
    image: &Image<[u8; 3]>,
    board: &B,
    settings: &Settings,
) -> Result<Multicolor<[f32; 4]>, dither::Error> {
    let Rect { width, height, .. } = *image.rect();
    let rgba = |color: [u8; 3], alpha: f32| {
        let [r, g, b] = color.map(|v| f32::from(v) / 255.);
        [r, g, b, alpha]
    };
    let palette = settings
        .palette()
        .into_iter()
        .map(|thread| {
            Thread::new(
                rgba(thread.color, thread.style.opacity),
                settings.thread_width_px(thread.style, width, height),
            )
        })
        .collect();
    Multicolor::new(
        image,
        board,
        palette,
        Some(rgba(settings.board(), 1.)),
        Srgb,
        Mix::new(Dithered, Soft::new(OkLab, SOFTNESS), Frac::from_num(0.5)),
        settings.multi.rings,
    )
}

impl<C: Send> IntoSchedule for Multicolor<C> {
    type Schedule = ByWidth;

    fn rect(&self) -> Rect<usize> {
        Multicolor::rect(self)
    }

    fn into_schedule(self, threads: u32) -> ByWidth {
        ByWidth::new(self.start(threads))
    }
}

/// Makes the thin threads wear the pixels out less than the widest one: the
/// raster draws them all one pixel wide. The decay of the settings is the one
/// of the widest thread.
pub struct ByWidth {
    schedule: MulticolorSchedule,
    widest: f32,
}

impl ByWidth {
    fn new(schedule: MulticolorSchedule) -> Self {
        let widest = schedule.layers().map(|(_, width)| width).fold(0., f32::max);
        Self { schedule, widest }
    }
}

impl Schedule for ByWidth {
    type Plane = RingPlane;

    fn rect(&self) -> Rect<usize> {
        self.schedule.rect()
    }

    fn layers(&self) -> impl ExactSizeIterator<Item = (&RingPlane, f32)> {
        self.schedule.layers()
    }

    /// Only read when the computation starts.
    fn opacity(&self, layer: usize) -> f32 {
        let width = self.schedule.layers().nth(layer).map_or(0., |(_, w)| w);
        self.schedule.opacity(layer) * width / self.widest
    }

    fn next(
        &mut self,
        refresh: impl FnMut(usize, &RingPlane),
    ) -> Option<ActiveLayer<'_, RingPlane>> {
        self.schedule.next(refresh)
    }

    fn remaining(&self) -> Option<usize> {
        self.schedule.remaining()
    }
}

#[cfg(test)]
mod tests {
    use string_art::Ellipse;
    use string_art::nails::Point;

    use super::*;
    use crate::settings::{Mode, SettingField};

    /// Opacity each layer wears the pixels out with.
    fn wear(settings: &Settings) -> Vec<f32> {
        let gray = image::RgbImage::from_pixel(64, 64, image::Rgb([90; 3]));
        let board = Ellipse::new(Rect::new(64., 64.), Point, 32, 2).unwrap();
        let schedule = multicolor(&gray.into(), &board, settings)
            .unwrap()
            .into_schedule(100);
        (0..settings.palette().len())
            .map(|layer| schedule.opacity(layer))
            .collect()
    }

    #[test]
    fn thinner_threads_wear_less() {
        let mut settings = Settings::default();
        settings.mode = Mode::Multi;
        while settings.multi.can_remove() {
            settings.multi.remove();
        }
        settings.multi.add();
        settings.apply(SettingField::ThreadOpacity, 0.5);
        assert_eq!(wear(&settings), [1., 0.5]);

        let width = SettingField::ThreadWidth.value(&settings);
        settings.apply(SettingField::ThreadWidth, width * 2.);
        let wear = wear(&settings);
        assert!((wear[0] - 0.5).abs() < 1e-6 && wear[1] == 0.5, "{wear:?}");
    }
}
