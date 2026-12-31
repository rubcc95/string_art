//! From the prepared image to the schedule of several threads.

use std::sync::atomic::AtomicBool;

use string_art::color::Image;
use string_art::geometry::Rect;
use string_art::multicolor::dither;
use string_art::multicolor::space::OkLab;
use string_art::multicolor::weighting::{Dithered, Mix, Soft, Weighting};
use string_art::{
    ActiveLayer, Board, Frac, Multicolor, MulticolorSchedule, RingPlane, Schedule, Thread,
};

use crate::pool::PoolExec;
use crate::settings::{Settings, Tracing};

use super::super::computation::IntoSchedule;

/// The threads of `settings` for `image`.
pub fn multicolor<B: Board>(
    exec: &PoolExec,
    image: &Image<[u8; 3]>,
    board: &B,
    settings: &Settings,
    cancel: &AtomicBool,
) -> Result<Threads, dither::Error> {
    let mix = settings.multi.mix;
    let soft = Soft::new(OkLab, settings.multi.softness);
    // `Frac` cannot represent 1, so the ends are not a blend.
    let threads = if mix <= 0. {
        weighted(exec, image, board, settings, cancel, Dithered)
    } else if mix >= 1. {
        weighted(exec, image, board, settings, cancel, soft)
    } else {
        let blend = Mix::new(soft, Dithered, Frac::from_num(mix));
        weighted(exec, image, board, settings, cancel, blend)
    };
    Ok(Threads {
        threads: threads?,
        tracing: settings.tracing,
    })
}

fn weighted<B: Board, W: Weighting<Prepared: Sync> + Sync>(
    exec: &PoolExec,
    image: &Image<[u8; 3]>,
    board: &B,
    settings: &Settings,
    cancel: &AtomicBool,
    weighting: W,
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
    Multicolor::new_with_exec(
        exec,
        image,
        board,
        palette,
        Some(rgba(settings.board(), 1.)),
        settings.multi.dither_space,
        weighting,
        settings.multi.rings,
        cancel,
    )
}

/// Several threads and how their lines become pixels.
pub struct Threads {
    threads: Multicolor<[f32; 4]>,
    tracing: Tracing,
}

impl IntoSchedule for Threads {
    type Schedule = ByWidth;

    fn rect(&self) -> Rect<usize> {
        self.threads.rect()
    }

    fn set_ring_factors(&mut self, factor: &dyn Fn(usize, usize) -> f32) {
        self.threads.set_ring_factors(factor);
    }

    fn into_schedule(self, threads: u32) -> ByWidth {
        ByWidth::new(self.threads.start(threads), self.tracing)
    }
}

/// Makes each thread wear the pixels out as much as it covers of them: the
/// raster draws them all one pixel wide, so their width in pixels scales their
/// decay, like their opacity.
///
/// With anti-aliasing the raster already draws each one as wide as it is, and
/// they keep their opacity alone.
pub struct ByWidth {
    schedule: MulticolorSchedule,
    tracing: Tracing,
}

impl ByWidth {
    fn new(schedule: MulticolorSchedule, tracing: Tracing) -> Self {
        Self { schedule, tracing }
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
        let opacity = self.schedule.opacity(layer);
        if self.tracing == Tracing::Antialiased {
            return opacity;
        }
        let width = self.schedule.layers().nth(layer).map_or(0., |(_, w)| w);
        opacity * width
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
    use string_art::nails::Point;
    use string_art::{Ellipse, Plane};

    use super::*;
    use crate::pool::Pool;
    use crate::settings::{Mode, SettingField};

    fn prepare(gray: image::RgbImage, board: &Ellipse<Point>, settings: &Settings) -> Threads {
        let (exec, never) = (Pool::new().executor(), AtomicBool::new(false));
        multicolor(&exec, &gray.into(), board, settings, &never).unwrap()
    }

    /// Opacity each layer wears the pixels out with.
    fn wear(settings: &Settings) -> Vec<f32> {
        let gray = image::RgbImage::from_pixel(64, 64, image::Rgb([90; 3]));
        let board = Ellipse::new(Rect::new(64., 64.), Point, 32, 2).unwrap();
        let schedule = prepare(gray, &board, settings).into_schedule(100);
        (0..settings.palette().len())
            .map(|layer| schedule.opacity(layer))
            .collect()
    }

    /// Weights of every layer for a gray image, with black and white threads
    /// on a red board.
    fn weights(mix: f64) -> Vec<Vec<Frac>> {
        let mut settings = Settings::default();
        settings.mode = Mode::Multi;
        settings.multi.board = [255, 0, 0];
        settings.multi.set_colors(&[[0; 3], [255; 3]]);
        settings.apply(SettingField::Mix, mix);
        settings.apply(SettingField::Softness, 0.5);
        let gray = image::RgbImage::from_pixel(64, 64, image::Rgb([120; 3]));
        let board = Ellipse::new(Rect::new(64., 64.), Point, 32, 2).unwrap();
        let schedule = prepare(gray, &board, &settings).into_schedule(100);
        schedule
            .layers()
            .map(|(plane, _)| (0..plane.len()).map(|p| plane.get(p)).collect())
            .collect()
    }

    #[test]
    fn the_mix_goes_from_the_dithering_to_the_closeness() {
        let hard = |w: &Frac| *w == Frac::ZERO || *w == Frac::MAX;
        assert!(weights(0.).iter().flatten().all(hard));
        // The image is flat: the closeness is the same all over the board.
        for layer in weights(1.) {
            let mut values: Vec<Frac> = layer.into_iter().filter(|w| *w > Frac::ZERO).collect();
            values.dedup();
            assert!(values.len() == 1 && values[0] < Frac::MAX, "{values:?}");
        }
        let blend = weights(0.5);
        assert!(blend.iter().flatten().any(|w| !hard(w)));
        assert_ne!(blend, weights(1.));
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
        // The default width in an image of 64 pixels.
        let thin = settings.thread_width_px(*settings.style(), 64, 64);
        assert_eq!(wear(&settings), [thin, 0.5 * thin]);

        let width = SettingField::ThreadWidth.value(&settings);
        settings.apply(SettingField::ThreadWidth, width * 2.);
        let wear = wear(&settings);
        assert!((wear[0] - thin).abs() < 1e-6, "{wear:?}");
        assert!((wear[1] - thin).abs() < 1e-6, "{wear:?}");
    }

    #[test]
    fn with_antialiasing_the_width_does_not_change_the_wear() {
        let mut settings = Settings::default();
        settings.mode = Mode::Multi;
        settings.tracing = Tracing::Antialiased;
        settings.multi.set_colors(&[[0; 3], [255; 3]]);
        settings.apply(SettingField::ThreadWidth, 1.);
        settings.apply(SettingField::ThreadOpacity, 0.5);
        assert_eq!(wear(&settings), [0.5, 1.]);
    }
}
