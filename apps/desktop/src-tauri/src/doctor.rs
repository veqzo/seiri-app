use crate::profiles::{run, ProfileState};
use seiri_core::{adapters::Adapter, doctor::Report};

/// Read-only Doctor run. The search path comes from this process, never
/// from IPC.
#[tauri::command]
pub async fn run_doctor(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
) -> Result<Report, String> {
    let adapter = crate::activation::adapter(&app)?;
    let search_path = std::env::var_os("PATH");
    run(&state, move |store| {
        Ok(adapter.doctor(store, search_path.as_deref()))
    })
    .await
}
