use crate::{
    activation::{home, ActivationState, CACHE_ERROR},
    profiles::{run, ProfileState},
};
use seiri_core::{
    activation,
    activation_apply::{self, PreparedView, DEFAULT_SKILL_MODE},
    file_transactions::AntigravityRoots,
    mcp::NativeSecretStore,
};
use serde::Serialize;
use std::sync::Arc;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    profile: String,
    rows: Vec<activation::PreviewRow>,
    tool_rules_deferred: bool,
    activation: PreparedView,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    backup_id: String,
}
fn roots(app: &tauri::AppHandle) -> Result<AntigravityRoots, String> {
    let home = home(app)?;
    let (codex, _) = crate::codex_activation::codex_home(&home, std::env::var_os("CODEX_HOME"))?;
    let antigravity = home.join(".gemini").join("config");
    let roots = AntigravityRoots::capture(
        &home.join(".seiri"), &antigravity, &home.join(".claude"), &codex,
        &home.join(".agents"), &home,
    ).map_err(|_| "Antigravity setup is unavailable or unsafe. Seiri, Antigravity, Claude, Codex and shared agent folders must exist as safe folders before activation.".to_string())?;
    Ok(roots)
}
#[tauri::command]
pub async fn status_antigravity_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
) -> Result<activation_apply::AntigravityStatus, String> {
    let roots = roots(&app)?;
    run(&state, move |_| {
        activation_apply::antigravity_status_with_vault(roots, Arc::new(NativeSecretStore))
            .map_err(|error| error.to_string())
    })
    .await
}
#[tauri::command]
pub async fn preview_antigravity_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    name: String,
) -> Result<Preview, String> {
    let roots = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        cache.invalidate();
        let draft = activation_apply::prepare_antigravity_with_vault(
            store,
            roots,
            &name,
            DEFAULT_SKILL_MODE,
            Arc::new(NativeSecretStore),
        );
        let activation = cache
            .replace_antigravity(draft)
            .map_err(|error| error.to_string())?;
        Ok(Preview {
            profile: name,
            rows: Vec::new(),
            tool_rules_deferred: false,
            activation,
        })
    })
    .await
}
#[tauri::command]
pub async fn apply_antigravity_activation(
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    token: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        let plan = cache
            .take_antigravity(&token)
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
pub async fn undo_antigravity_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    transaction_id: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let roots = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::undo_antigravity_with_vault(
            roots,
            &transaction_id,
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
pub async fn recover_antigravity_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    acknowledged: bool,
) -> Result<(), String> {
    let roots = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::recover_antigravity_with_vault(
            roots,
            acknowledged,
            Arc::new(NativeSecretStore),
        )
        .map_err(|error| error.to_string())
    })
    .await
}
