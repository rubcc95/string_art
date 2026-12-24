//! What the string_art application does, without its user interface.
//!
//! A [`Workspace`] is one imported image with its settings and computations.
//! The window forwards every user action to it and calls [`Workspace::tick`]
//! often; everything slow runs on a [`Pool`], and nothing here blocks the
//! calling thread.

pub mod config;
pub mod guard;
pub mod i18n;
pub mod import;
pub mod memory;
mod pool;
mod raster;
pub mod settings;
pub mod units;
pub mod workspace;

pub use pool::{Pool, PoolExec};
pub use workspace::Workspace;

// Shared with the gpui application while both exist.
rust_i18n::i18n!("../string_art_app/locales", fallback = "en");

/// Reads the configuration and sets up the panic hook, the memory budget, the
/// language and the units. Call it once, on the main thread, before anything
/// else.
pub fn init() -> config::Config {
    guard::install_hook();
    memory::init();
    let config = config::Config::load();
    i18n::init(&config);
    units::init(&config);
    config
}
