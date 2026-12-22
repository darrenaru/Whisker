#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod platform;
mod snapshot;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--snapshot" || a == "--verify-render") {
        let dir = args.get(i + 1).map_or_else(|| std::path::PathBuf::from("snapshots"), std::path::PathBuf::from);
        let done = snapshot::run(&dir);
        platform::gpu::forget();
        if let Err(e) = done {
            eprintln!("snapshot: {e}");
            std::process::exit(1);
        }
        return;
    }
    app::run();
    platform::gpu::forget();
}
