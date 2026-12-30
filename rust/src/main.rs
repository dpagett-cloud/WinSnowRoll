//! Entry point. The windowing code is in app.rs.
#![windows_subsystem = "windows"]

mod app;
mod engine;
mod ffi;
mod frame_timer;
mod geom;
mod icon;
mod raster;
mod renderer;
mod settings;
mod settings_ui;
mod surfaces;
mod tray;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(app::run(&args));
}
