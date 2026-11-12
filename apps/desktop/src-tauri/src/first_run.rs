use seiri_core::first_run::Setup;

/// Read-only setup summary for the first-run screen. The search path comes
/// from this process and the root from the native side, never from IPC.
#[tauri::command]
pub async fn detect_setup(app: tauri::AppHandle) -> Result<Setup, String> {
    let adapter = crate::activation::adapter(&app)?;
    let search_path = std::env::var_os("PATH");
    tauri::async_runtime::spawn_blocking(move || adapter.setup(search_path.as_deref()))
        .await
        .map_err(|_| "Setup detection failed. Retry the operation.".to_string())
}
