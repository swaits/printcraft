//! PrintCraft: simple, color-managed photo printing over IPP.

#![allow(clippy::chunks_exact_to_as_chunks)]

mod app;
mod color;
mod cups;
mod discover;
mod imgio;
mod job;
mod layout;
mod raster;
mod theme;
#[cfg(test)]
mod tests;

fn main() -> eframe::Result {
    let arg = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("PrintCraft")
            .with_app_id("printcraft")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([760.0, 560.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("PrintCraft", opts, Box::new(move |cc| Ok(Box::new(app::App::new(cc, arg)))))
}
