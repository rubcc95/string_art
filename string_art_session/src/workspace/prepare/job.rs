//! One request for a computation, and what comes out of it.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use image::RgbaImage;
use rust_i18n::t;
use uom::si::length::millimeter;

use crate::memory;
use crate::pool::PoolExec;
use crate::settings::Settings;

use super::build::{PreparedComputation, build_computation};
use super::crop::{ImageKey, PreparedImage, prepare_image};
use super::progress::{Progress, Stage};

pub enum PrepareSource {
    /// Crop and rescale the source image.
    Image { rgba: Arc<RgbaImage>, key: ImageKey },
    /// Reuse the image already prepared for the current frame.
    Cached(Arc<PreparedImage>),
}

pub struct PrepareJob {
    pub key: ImageKey,
    pub image_rev: u64,
    pub settings_rev: u64,
    pub source: PrepareSource,
    pub settings: Settings,
    pub cancel: Arc<AtomicBool>,
}

pub struct Prepared {
    pub key: ImageKey,
    pub image_rev: u64,
    pub settings_rev: u64,
    /// `None` when the image itself could not be prepared; `computation`
    /// then carries the error.
    pub image: Option<Arc<PreparedImage>>,
    pub settings: Settings,
    pub computation: Result<PreparedComputation, PrepareError>,
}

#[derive(Debug, Clone)]
pub enum PrepareError {
    Cancelled,
    Message(String),
}

/// The error shown when `bytes` do not fit in memory.
pub(super) fn out_of_memory(bytes: usize) -> PrepareError {
    PrepareError::Message(
        t!(
            "prepare.error.memory",
            needed = memory::format_mib(bytes),
            available = memory::format_mib(memory::available())
        )
        .to_string(),
    )
}

/// The synchronous part of one job: the prepared image (reused or built) and
/// the computation on top of it.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_job(
    source: PrepareSource,
    settings: Settings,
    exec: PoolExec,
    cancel: &AtomicBool,
    progress: &Progress,
    _image_rev: u64,
    _settings_rev: u64,
) -> (
    Option<Arc<PreparedImage>>,
    Result<PreparedComputation, PrepareError>,
) {
    let image = match source {
        PrepareSource::Cached(image) => image,
        PrepareSource::Image { rgba, key } => {
            progress.enter(Stage::Image);
            match prepare_image(&rgba, key) {
                Ok(image) => Arc::new(image),
                Err(error) => {
                    prep_log!("image failed: image_rev={_image_rev} settings_rev={_settings_rev}");
                    return (None, Err(error));
                }
            }
        }
    };

    if cancel.load(Ordering::Relaxed) {
        prep_log!(
            "computation skipped (superseded): image_rev={_image_rev} settings_rev={_settings_rev}"
        );
        return (Some(image), Err(PrepareError::Cancelled));
    }

    prep_log!(
        "computation start/restart: image_rev={} settings_rev={} nails={} min_distance={} radius={:.2}mm threads={} image={}x{}",
        _image_rev,
        _settings_rev,
        settings.nail_count,
        settings.min_nail_distance,
        settings.nail_radius.get::<millimeter>(),
        settings.threads,
        image.width,
        image.height
    );
    let computation = build_computation(&image, settings, exec, cancel, progress);
    (Some(image), computation)
}

/// The error shown when a job hit a bug (a panic) instead of finishing.
pub(super) fn internal_error() -> PrepareError {
    PrepareError::Message(t!("prepare.error.internal").to_string())
}
