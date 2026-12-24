//! Decoding of the images the user wants to turn into string art.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};

use image::{
    DynamicImage, ImageDecoder as _, ImageError, ImageFormat, ImageReader, Limits, RgbaImage,
    error::LimitErrorKind,
};
use rust_i18n::t;

use crate::guard;
use crate::memory::{self, Lease};
use crate::pool::Pool;

/// Largest side accepted after decoding, before any downscaling.
const MAX_DIMENSION: u32 = 8192;
/// Largest number of pixels accepted after decoding.
const MAX_PIXELS: u64 = 40_000_000;
/// The source is downscaled to this size before it is kept for the
/// computation. It is far above any resolution the computation will use.
const MAX_SOURCE_DIMENSION: u32 = 4096;
/// The texture handed to the GPU is downscaled to this size.
const MAX_PREVIEW_DIMENSION: u32 = 2048;

const SUPPORTED_FORMATS: &[ImageFormat] = &[
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::WebP,
    ImageFormat::Gif,
    ImageFormat::Bmp,
    ImageFormat::Tiff,
    ImageFormat::Ico,
    ImageFormat::Pnm,
    ImageFormat::Qoi,
    ImageFormat::Tga,
];

/// File extensions accepted by the platform file dialogs.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "ico", "pnm", "pbm", "pgm", "ppm",
    "pam", "qoi", "tga",
];

/// An image decoded and ready to be shown and, later, turned into string art.
pub struct ImportedImage {
    pub name: String,
    /// The decoded source, at most [`MAX_SOURCE_DIMENSION`] on its largest side.
    /// Shared with the background preparation without copying it.
    pub rgba: Arc<RgbaImage>,
    /// A downscaled copy for the preview. The window takes it.
    pub preview: RgbaImage,
    pub width: u32,
    pub height: u32,
    /// Budget share of `rgba` and `preview`.
    _lease: Lease<'static>,
}

/// Whether a path has an extension that looks like an image.
///
/// The content is still sniffed before decoding, so a wrong extension is not
/// enough to reject a file: this is only used to filter the dialogs and to
/// pick a file out of a drop. `None` means "no usable extension": the caller
/// should let the decoder decide by content.
pub fn extension_support(path: &Path) -> Option<bool> {
    let extension = path.extension()?.to_str()?;
    Some(
        SUPPORTED_EXTENSIONS
            .iter()
            .any(|supported| extension.eq_ignore_ascii_case(supported)),
    )
}

/// Picks the file of a drop to import: the first one with a supported image
/// extension, or, failing that, the first one without a usable extension since
/// the decoder can still identify it by content.
pub fn select_drop_path(paths: &[PathBuf]) -> Option<&PathBuf> {
    paths
        .iter()
        .find(|path| matches!(extension_support(path), Some(true)))
        .or_else(|| paths.iter().find(|path| extension_support(path).is_none()))
}

/// Error shown when the user picks or drops a file with a known but
/// unsupported extension, such as a video.
pub fn unsupported_file_message(name: &str) -> String {
    t!("import.error.unsupported_file", name = name).to_string()
}

/// Decodes an image from its bytes.
///
/// Every large buffer is accounted for in the memory budget before it is
/// allocated: the dimensions are read from the header and checked first, the
/// peak of the whole decode is leased, and only then is the image decoded.
/// The decoded image is downscaled before anything else (rotation, RGBA
/// conversion) so those steps work on the small copy.
pub fn decode(name: impl Into<String>, bytes: &[u8]) -> Result<ImportedImage, ImportError> {
    let name = name.into();
    let format = detect_format(&name, bytes)?;
    if !SUPPORTED_FORMATS.contains(&format) {
        return Err(ImportError::UnsupportedFormat);
    }

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    // Decoders that honour it refuse to allocate more than what is left.
    limits.max_alloc = Some(memory::available() as u64);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(ImportError::from_image)?;

    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(ImportError::Decode("the image is empty".to_string()));
    }
    if width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err(ImportError::TooLarge);
    }

    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let plan = DecodePlan::new(width, height, decoder.total_bytes(), orientation);
    let mut lease = memory::try_lease(plan.peak()).ok_or(ImportError::OutOfMemory {
        needed: plan.peak(),
    })?;

    let decoded = DynamicImage::from_decoder(decoder).map_err(ImportError::from_image)?;
    let mut small = if (plan.reduced_width, plan.reduced_height) == (width, height) {
        decoded
    } else {
        // Area average: no intermediate buffer, unlike `resize`.
        decoded.thumbnail_exact(plan.reduced_width, plan.reduced_height)
    };
    small.apply_orientation(orientation);
    // No copy when the image already is RGBA8.
    let rgba = small.into_rgba8();

    let (preview_width, preview_height) = (plan.preview_width, plan.preview_height);
    let preview = if (preview_width, preview_height) == (rgba.width(), rgba.height()) {
        rgba.clone()
    } else {
        image::imageops::thumbnail(&rgba, preview_width, preview_height)
    };

    // The decode peak is over; keep what stays alive with the workspace.
    lease.shrink_to(plan.kept());

    Ok(ImportedImage {
        name,
        width: rgba.width(),
        height: rgba.height(),
        rgba: Arc::new(rgba),
        preview,
        _lease: lease,
    })
}

/// Sizes of every buffer [`decode`] allocates, known from the header alone.
#[derive(Debug, Clone, Copy, PartialEq)]
struct DecodePlan {
    /// The decoded image, in its own pixel format.
    decoded_bytes: usize,
    /// Size of the downscaled copy, before applying the orientation.
    reduced_width: u32,
    reduced_height: u32,
    /// Same pixel format as the decoded image.
    reduced_bytes: usize,
    /// The RGBA source kept for the computation.
    source_bytes: usize,
    preview_width: u32,
    preview_height: u32,
    preview_bytes: usize,
}

impl DecodePlan {
    fn new(
        width: u32,
        height: u32,
        decoded_bytes: u64,
        orientation: image::metadata::Orientation,
    ) -> Self {
        use image::metadata::Orientation::*;

        let swaps = matches!(
            orientation,
            Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH
        );
        // The limits apply to the image as shown, after the orientation.
        let (shown_width, shown_height) = if swaps {
            (height, width)
        } else {
            (width, height)
        };
        let (source_width, source_height) = fit(shown_width, shown_height, MAX_SOURCE_DIMENSION);
        let (reduced_width, reduced_height) = if swaps {
            (source_height, source_width)
        } else {
            (source_width, source_height)
        };
        let (preview_width, preview_height) =
            fit(source_width, source_height, MAX_PREVIEW_DIMENSION);

        let pixels = |w: u32, h: u32| w as usize * h as usize;
        let decoded_bytes = usize::try_from(decoded_bytes).unwrap_or(usize::MAX);
        let bytes_per_pixel = decoded_bytes.div_ceil(pixels(width, height).max(1));
        Self {
            decoded_bytes,
            reduced_width,
            reduced_height,
            reduced_bytes: pixels(reduced_width, reduced_height).saturating_mul(bytes_per_pixel),
            source_bytes: pixels(source_width, source_height) * 4,
            preview_width,
            preview_height,
            preview_bytes: pixels(preview_width, preview_height) * 4,
        }
    }

    /// Upper bound of what is alive at once: the decoded image and its
    /// downscaled copy, the copy the orientation makes of it, the RGBA
    /// conversion and the preview.
    fn peak(&self) -> usize {
        self.decoded_bytes
            .saturating_add(self.reduced_bytes.saturating_mul(2))
            .saturating_add(self.source_bytes)
            .saturating_add(self.preview_bytes)
    }

    /// What the imported image keeps once decoded.
    fn kept(&self) -> usize {
        self.source_bytes + self.preview_bytes
    }
}

fn detect_format(name: &str, bytes: &[u8]) -> Result<ImageFormat, ImportError> {
    if let Ok(format) = image::guess_format(bytes) {
        return Ok(format);
    }
    // Formats without magic bytes (notably TGA) can still be identified by
    // their extension.
    ImageFormat::from_path(name).map_err(|_| ImportError::UnsupportedFormat)
}

fn fit(width: u32, height: u32, max: u32) -> (u32, u32) {
    let largest = width.max(height);
    if largest <= max {
        return (width, height);
    }
    let scale = f64::from(max) / f64::from(largest);
    (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    )
}

/// Decodes an image on `pool`.
///
/// A panic while decoding (a bug) becomes [`ImportError::Internal`].
pub struct Decoding {
    result: Receiver<Result<ImportedImage, ImportError>>,
    /// Raised when the thread decoding dies, which only happens with
    /// `panic = "abort"`: nothing would be sent then.
    crashed: Arc<AtomicBool>,
}

impl Decoding {
    pub fn start(pool: &Pool, name: String, bytes: Vec<u8>) -> Self {
        let (sender, result) = mpsc::channel();
        let crashed = Arc::new(AtomicBool::new(false));
        let raised = crashed.clone();
        pool.spawn(move || {
            let on_panic = || {
                if cfg!(panic = "abort") {
                    raised.store(true, Ordering::Release);
                }
            };
            let result = guard::guarded(on_panic, || decode(name, &bytes))
                .unwrap_or(Err(ImportError::Internal));
            let _ = sender.send(result);
        });
        Self { result, crashed }
    }

    /// The result, once there is one. Never blocks.
    pub fn poll(&self) -> Option<Result<ImportedImage, ImportError>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err(ImportError::Internal)),
            Err(TryRecvError::Empty) => self
                .crashed
                .load(Ordering::Acquire)
                .then_some(Err(ImportError::Internal)),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("The file could not be read: {0}")]
    Read(String),
    #[error("The file is not a supported image")]
    UnsupportedFormat,
    #[error("The image could not be decoded: {0}")]
    Decode(String),
    #[error("The image is too large (max. 8192 px per side and 40 megapixels)")]
    TooLarge,
    #[error("Not enough memory to import the image ({needed} bytes)")]
    OutOfMemory { needed: usize },
    #[error("Internal error while importing the image")]
    Internal,
}

impl ImportError {
    /// The message shown to the user. `Display` stays in English because it is
    /// also used by logs and tests; only the UI is localized.
    pub fn localized(&self) -> String {
        match self {
            Self::Read(error) => t!("import.error.read", error = error).to_string(),
            Self::UnsupportedFormat => t!("import.error.unsupported").to_string(),
            Self::Decode(error) => t!("import.error.decode", error = error).to_string(),
            Self::TooLarge => t!("import.error.too_large").to_string(),
            Self::OutOfMemory { needed } => t!(
                "import.error.memory",
                needed = memory::format_mib(*needed),
                available = memory::format_mib(memory::available())
            )
            .to_string(),
            Self::Internal => t!("import.error.internal").to_string(),
        }
    }

    /// Maps the limits of the decoder to our own errors.
    fn from_image(error: ImageError) -> Self {
        match &error {
            ImageError::Limits(limit) => match limit.kind() {
                LimitErrorKind::DimensionError => Self::TooLarge,
                LimitErrorKind::InsufficientMemory => Self::OutOfMemory { needed: 0 },
                _ => Self::Decode(error.to_string()),
            },
            _ => Self::Decode(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image =
            image::RgbImage::from_fn(width, height, |x, y| image::Rgb([x as u8, y as u8, 0]));
        let mut bytes = Cursor::new(Vec::new());
        image
            .write_to(&mut bytes, ImageFormat::Png)
            .expect("failed to encode the test image");
        bytes.into_inner()
    }

    #[test]
    fn decodes_a_png() {
        let image = decode("test.png", &png(64, 32)).expect("the image should decode");
        assert_eq!((image.width, image.height), (64, 32));
        assert_eq!((image.rgba.width(), image.rgba.height()), (64, 32));
        assert_eq!(image.preview.width(), 64);
    }

    #[test]
    fn downsizes_large_sources_and_previews() {
        let image = decode("test.png", &png(5000, 1000)).expect("the image should decode");
        assert_eq!((image.width, image.height), (4096, 819));
        assert_eq!(image.preview.dimensions(), (2048, 410));
    }

    #[test]
    fn rejects_corrupt_data() {
        assert!(matches!(
            decode("test", b"definitely not an image"),
            Err(ImportError::UnsupportedFormat)
        ));
        assert!(matches!(
            decode("test.png", b"definitely not an image"),
            Err(ImportError::Decode(_))
        ));
    }

    #[test]
    fn recognizes_supported_extensions() {
        assert_eq!(extension_support(Path::new("photo.JPEG")), Some(true));
        assert_eq!(extension_support(Path::new("drawing.tga")), Some(true));
        assert_eq!(extension_support(Path::new("notes.txt")), Some(false));
        assert_eq!(extension_support(Path::new("no-extension")), None);
    }

    #[test]
    fn selects_the_file_of_a_drop_to_import() {
        let png = PathBuf::from("photo.png");
        let txt = PathBuf::from("notes.txt");
        let unknown = PathBuf::from("mystery");

        assert_eq!(
            select_drop_path(&[txt.clone(), png.clone()]),
            Some(&png),
            "the supported image wins over unsupported files"
        );
        assert_eq!(
            select_drop_path(&[txt.clone(), unknown.clone()]),
            Some(&unknown),
            "a file without an extension is attempted by content"
        );
        assert_eq!(select_drop_path(&[txt]), None);
        assert_eq!(select_drop_path(&[]), None);
    }
}
