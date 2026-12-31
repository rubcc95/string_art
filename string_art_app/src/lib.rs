//! The String Art application, drawn with rune.
//!
//! Everything it does lives in `string_art_session`; this crate only shows it
//! and forwards what the user does. It is a library so that each platform can
//! have its own entry point: the binary (desktop and web) and `android/`.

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

/// Opens the window and runs the application.
pub fn run() {
    application().run();
}
