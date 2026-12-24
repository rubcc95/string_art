//! The String Art application, drawn with rune.
//!
//! Everything it does lives in `string_art_session`; this crate only shows it
//! and forwards what the user does.

#![cfg_attr(target_family = "wasm", no_main)]
// Release builds on Windows open no console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod computation;
mod ellipse;
mod import;
mod prefs;
#[cfg(any(test, feature = "tooling"))]
mod scenes;
mod settings;
mod sidebar;
#[cfg(test)]
mod tests;
mod theme;

/// The text `key` in the current language.
macro_rules! t {
    ($key:expr $(, $name:ident = $value:expr)* $(,)?) => {
        string_art_session::i18n::translate(
            $key,
            &[$((stringify!($name), AsRef::<str>::as_ref(&$value))),*],
        )
    };
}
pub(crate) use t;

fn application() -> rune::App<app::State> {
    let mut spec = rune::AppSpec::new("String Art", (1280., 800.), app::init, app::view);
    spec.min_size = Some((720., 520.));
    spec.poll = Some(app::poll);
    #[cfg(any(test, feature = "tooling"))]
    {
        spec.scenes = scenes::ALL;
    }
    rune::App::new(spec)
        .app_id("string_art")
        .maximized(true)
        .titlebar(rune::Titlebar::new(theme::TITLE_BAR_HEIGHT).own_frame(true))
}

#[cfg(not(target_family = "wasm"))]
fn main() {
    application().run();
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    // The workers instantiate this module too.
    if !wasm_thread::is_web_worker_thread() {
        application().run();
    }
}
