use crate::profiles::{run, ProfileState};
use seiri_core::{
    activation::{self, Status},
    activation_apply::{self, PlanCache, PreparedView},
};
use serde::Serialize;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct ActivationState(Arc<Mutex<PlanCache>>);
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
const CACHE_ERROR: &str = "Activation storage is unavailable. Restart Seiri.";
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

#[tauri::command]
pub async fn preview_profile_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    name: String,
) -> Result<Preview, String> {
    let home = home(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        cache.invalidate();
        let comparison =
            activation::preview(store, &home.join(".seiri"), &home.join(".claude"), &name)
                .map_err(|error| error.to_string())?;
        let mut draft =
            activation_apply::prepare(store, &home.join(".seiri"), &home.join(".claude"), &name);
        if comparison
            .rows
            .iter()
            .any(|row| row.status == Status::Blocked)
        {
            draft.plan = None;
            draft
                .view
                .blockers
                .push("Resolve blocked library or target comparisons before activation.".into());
        }
        let activation = cache.replace(draft).map_err(|error| error.to_string())?;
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
    let home = home(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        let plan = cache.take(&token).map_err(|error| error.to_string())?;
        plan.apply(
            store,
            &home.join(".seiri"),
            &home.join(".claude"),
            acknowledged,
        )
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
    let home = home(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::undo(
            &home.join(".seiri"),
            &home.join(".claude"),
            &transaction_id,
            acknowledged,
        )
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
    let home = home(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::recover(&home.join(".seiri"), &home.join(".claude"), acknowledged)
            .map_err(|error| error.to_string())
    })
    .await
}
