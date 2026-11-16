use crate::profiles::{run, ProfileState};
use seiri_core::{
    activation,
    activation_apply::{PlanCache, PreparedView},
    adapters::{Adapter, ClaudeCodeAdapter},
};
use serde::Serialize;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct ActivationState(pub(crate) Arc<Mutex<PlanCache>>);
#[derive(Serialize)]
pub struct Preview {
    #[serde(flatten)]
    comparison: activation::Preview,
    activation: PreparedView,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    backup_id: String,
}
pub(crate) const CACHE_ERROR: &str = "Activation storage is unavailable. Restart Seiri.";
#[cfg(not(feature = "activation-smoke"))]
pub(crate) fn home(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    use tauri::Manager;
    app.path()
        .home_dir()
        .map_err(|_| "The home folder is unavailable. Restart Seiri.".into())
}
#[cfg(feature = "activation-smoke")]
pub(crate) fn home(_app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    crate::activation_smoke::home()
}

pub(crate) fn adapter(app: &tauri::AppHandle) -> Result<ClaudeCodeAdapter, String> {
    let home = home(app)?;
    ClaudeCodeAdapter::new(home.join(".seiri"), home.join(".claude"))
        .map_err(|_| "The home folder is unavailable. Restart Seiri.".into())
}

#[tauri::command]
pub async fn preview_profile_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    name: String,
) -> Result<Preview, String> {
    let adapter = adapter(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        cache.invalidate();
        let plan = adapter
            .plan(store, &name)
            .map_err(|error| error.to_string())?;
        let comparison = plan.comparison;
        let activation = cache
            .replace(plan.draft)
            .map_err(|error| error.to_string())?;
        Ok(Preview {
            comparison,
            activation,
        })
    })
    .await
}

#[tauri::command]
pub async fn apply_profile_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    token: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let adapter = adapter(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        let plan = cache.take(&token).map_err(|error| error.to_string())?;
        adapter
            .apply(store, plan, acknowledged)
            .map(|record| Receipt {
                backup_id: record.id,
            })
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn undo_profile_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    transaction_id: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let adapter = adapter(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        adapter
            .revert(&transaction_id, acknowledged)
            .map(|record| Receipt {
                backup_id: record.id,
            })
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn recover_profile_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    acknowledged: bool,
) -> Result<(), String> {
    let adapter = adapter(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        adapter
            .recover(acknowledged)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn release_mcp_ownership(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    acknowledged: bool,
) -> Result<(), String> {
    let home = home(&app)?;
    let (codex, _) = crate::codex_activation::codex_home(&home, std::env::var_os("CODEX_HOME"))?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        seiri_core::activation_apply::release_mcp_coordinated_with_vault(
            &home.join(".seiri"),
            &home.join(".claude"),
            &codex,
            &home.join(".agents"),
            &home.join(".gemini").join("config"),
            &home,
            acknowledged,
            Arc::new(seiri_core::mcp::NativeSecretStore),
        )
        .map_err(|error| error.to_string())
    })
    .await
}
