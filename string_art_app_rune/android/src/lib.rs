//! Entry point of the Android version, loaded by `dev.rune.RuneActivity`.

#![cfg(target_os = "android")]

rune::android_main!(string_art_app_rune::run);
