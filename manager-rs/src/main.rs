//! GML Manager, the main window.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod cfg;
mod game;
mod install;
mod net;
mod plugin;
mod settings;
mod theme;
mod util;
mod ui;
#[cfg(test)]
mod tests;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1000.0, 700.0]).with_min_inner_size([760.0, 480.0]).with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("GML Manager", options, Box::new(|cc| Ok(Box::new(ui::App::new(&cc.egui_ctx)))))
}
