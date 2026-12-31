//! Entry point of the desktop and web versions.

#![cfg_attr(target_family = "wasm", no_main)]
// Release builds on Windows open no console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_family = "wasm"))]
fn main() {
    string_art_app_rune::run();
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    // The workers instantiate this module too.
    if !wasm_thread::is_web_worker_thread() {
        string_art_app_rune::run();
    }
}
