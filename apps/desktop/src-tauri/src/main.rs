#![cfg_attr(
    all(not(debug_assertions), not(feature = "startup-bench")),
    windows_subsystem = "windows"
)]

#[cfg(feature = "startup-bench")]
mod startup_bench;

fn main() {
    #[cfg(feature = "startup-bench")]
    let started = std::time::Instant::now();

    let builder = tauri::Builder::default();
    #[cfg(feature = "startup-bench")]
    let builder = builder.plugin(startup_bench::plugin(started));

    builder
        .run(tauri::generate_context!())
        .expect("failed to start Seiri");
}
