use crate::{
    activation::{home, ActivationState, CACHE_ERROR},
    profiles::{run, ProfileState},
};
use seiri_core::{
    activation_apply::{self, GroupRoots, GroupStatus, PreparedView},
    mcp::NativeSecretStore,
};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    profile: String,
    activation: PreparedView,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    backup_id: String,
}
const ROOTS_ERROR: &str = "Mixed-target setup is unavailable or unsafe. The Seiri, Claude, Codex, shared agent (.agents) and Antigravity (.gemini/config) folders must all exist as safe folders before a group activation, even when the profile targets only some of the agents.";

fn seiri(home: &Path) -> PathBuf {
    home.join(".seiri")
}
fn roots(app: &tauri::AppHandle) -> Result<(PathBuf, GroupRoots), String> {
    let home = home(app)?;
    let (codex, _) = crate::codex_activation::codex_home(&home, std::env::var_os("CODEX_HOME"))?;
    let roots = GroupRoots::capture(
        &seiri(&home),
        &home.join(".claude"),
        &codex,
        &home.join(".agents"),
        &home.join(".gemini").join("config"),
        &home,
    )
    .map_err(|_| ROOTS_ERROR.to_string())?;
    Ok((seiri(&home), roots))
}
#[tauri::command]
pub async fn status_group_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
) -> Result<GroupStatus, String> {
    let (seiri, roots) = roots(&app)?;
    run(&state, move |_| {
        activation_apply::group_status_with_vault(&seiri, roots, Arc::new(NativeSecretStore))
            .map_err(|error| error.to_string())
    })
    .await
}
#[tauri::command]
pub async fn preview_group_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    name: String,
) -> Result<Preview, String> {
    let (seiri, roots) = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        cache.invalidate();
        let draft = activation_apply::prepare_group_with_vault(
            store,
            &seiri,
            roots,
            &name,
            Arc::new(NativeSecretStore),
        );
        let activation = cache
            .replace_group(draft)
            .map_err(|error| error.to_string())?;
        Ok(Preview {
            profile: name,
            activation,
        })
    })
    .await
}
#[tauri::command]
pub async fn apply_group_activation(
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    token: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        let plan = cache
            .take_group(&token)
            .map_err(|error| error.to_string())?;
        plan.apply(store, acknowledged)
            .map(|record| Receipt {
                backup_id: record.id,
            })
            .map_err(|error| error.to_string())
    })
    .await
}
#[tauri::command]
pub async fn undo_group_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let (seiri, roots) = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::undo_group_with_vault(
            &seiri,
            roots,
            acknowledged,
            Arc::new(NativeSecretStore),
        )
        .map(|record| Receipt {
            backup_id: record.id,
        })
        .map_err(|error| error.to_string())
    })
    .await
}
#[tauri::command]
pub async fn recover_group_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    acknowledged: bool,
) -> Result<(), String> {
    let (seiri, roots) = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::recover_group_with_vault(
            &seiri,
            roots,
            acknowledged,
            Arc::new(NativeSecretStore),
        )
        .map_err(|error| error.to_string())
    })
    .await
}
