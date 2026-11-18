#![cfg_attr(
    all(not(debug_assertions), not(feature = "startup-bench")),
    windows_subsystem = "windows"
)]

mod activation;
#[cfg(feature = "activation-smoke")]
mod activation_smoke;
mod antigravity_activation;
mod codex_activation;
mod doctor;
mod first_run;
mod group_activation;
mod library;
mod profiles;
mod projects;
#[cfg(feature = "startup-bench")]
mod startup_bench;
#[cfg_attr(target_os = "linux", allow(dead_code))]
mod tray;
#[cfg(any(windows, target_os = "macos"))]
mod tray_native;

use tauri::Manager;

fn main() {
    #[cfg(feature = "startup-bench")]
    let started = std::time::Instant::now();

    let builder = tauri::Builder::default();
    #[cfg(feature = "startup-bench")]
    let builder = builder.plugin(startup_bench::plugin(started));

    builder
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            app.manage(activation::ActivationState::default());
            let home = activation::home(app.handle())?;
            app.manage(profiles::ProfileState::new(home.join(".seiri"), home));
            app.manage(tray::Navigation::default());
            #[cfg(any(windows, target_os = "macos"))]
            tray_native::install(app.handle());
            #[cfg(feature = "activation-smoke")]
            app.get_webview_window("main")
                .ok_or("Missing smoke window")?
                .set_title("Seiri · Activation test")?;
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(any(windows, target_os = "macos"))]
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Focused(false)) {
                tray_native::refresh(window.app_handle());
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            profiles::list_profiles,
            profiles::create_profile,
            profiles::rename_profile,
            profiles::duplicate_profile,
            profiles::load_profile_references,
            profiles::save_profile_references,
            profiles::estimate_profile_tokens,
            activation::preview_profile_activation,
            activation::apply_profile_activation,
            activation::undo_profile_activation,
            activation::recover_profile_activation,
            activation::release_mcp_ownership,
            antigravity_activation::preview_antigravity_activation,
            antigravity_activation::status_antigravity_activation,
            antigravity_activation::apply_antigravity_activation,
            antigravity_activation::undo_antigravity_activation,
            antigravity_activation::recover_antigravity_activation,
            codex_activation::preview_codex_activation,
            codex_activation::apply_codex_activation,
            codex_activation::undo_codex_activation,
            codex_activation::recover_codex_activation,
            codex_activation::release_codex_mcp_ownership,
            group_activation::preview_group_activation,
            group_activation::status_group_activation,
            group_activation::apply_group_activation,
            group_activation::undo_group_activation,
            group_activation::recover_group_activation,
            doctor::run_doctor,
            first_run::detect_setup,
            library::list_library,
            library::preview_library_item,
            library::import_claude_library,
            library::import_claude_mcp,
            projects::list_projects,
            projects::register_project,
            projects::relink_project,
            projects::unregister_project,
            projects::preview_project_activation,
            projects::apply_project_activation,
            projects::undo_project_activation,
            projects::release_project_activation,
            tray::take_tray_navigation,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Seiri");
}
