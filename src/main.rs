//! SoulSnip desktop binary entrypoint.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use soulsnip::{SoulSnipApp, build_native_options};

fn main() -> eframe::Result {
    let native_options = build_native_options();
    eframe::run_native(
        "SoulSnip",
        native_options,
        Box::new(|cc| Ok(Box::new(SoulSnipApp::new(cc)))),
    )
}
