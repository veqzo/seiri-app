#![cfg_attr(
    all(not(debug_assertions), not(feature = "startup-bench")),
    windows_subsystem = "windows"
)]

mod library;
mod profiles;
#[cfg(feature = "startup-bench")]
mod startup_bench;

use tauri::Manager;

fn main() {
    #[cfg(feature = "startup-bench")]
    let started = std::time::Instant::now();

    let builder = tauri::Builder::default();
    #[cfg(feature = "startup-bench")]
    let builder = builder.plugin(startup_bench::plugin(started));

    builder
        .setup(|app| {
            app.manage(profiles::ProfileState::new(
                app.path().home_dir()?.join(".seiri"),
            ));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            profiles::list_profiles,
            profiles::create_profile,
            profiles::rename_profile,
            profiles::duplicate_profile,
            profiles::load_profile_references,
            profiles::save_profile_references,
            profiles::preview_profile_activation,
            library::list_library,
            library::preview_library_item,
            library::import_claude_library,
            library::import_claude_mcp,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Seiri");
}
