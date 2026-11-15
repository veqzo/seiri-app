use crate::{
    activation::{home, ActivationState, CACHE_ERROR},
    profiles::{run, ProfileState},
};
use seiri_core::{
    activation,
    activation_apply::{self, PreparedView, DEFAULT_SKILL_MODE},
    file_transactions::CodexProfileRoots,
    mcp::NativeSecretStore,
};
use serde::Serialize;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    profile: String,
    rows: Vec<activation::PreviewRow>,
    tool_rules_deferred: bool,
    activation: PreparedView,
    codex_home: String,
    codex_home_source: &'static str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    backup_id: String,
}
pub(crate) fn codex_home(
    home: &Path,
    configured: Option<OsString>,
) -> Result<(PathBuf, &'static str), String> {
    match configured {
        Some(value) => {
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return Err("CODEX_HOME must be an absolute folder path.".into());
            }
            Ok((path, "environment"))
        }
        None => Ok((home.join(".codex"), "default")),
    }
}
fn roots(app: &tauri::AppHandle) -> Result<(CodexProfileRoots, PathBuf, &'static str), String> {
    let home = home(app)?;
    let (codex, source) = codex_home(&home, std::env::var_os("CODEX_HOME"))?;
    let roots = CodexProfileRoots::capture(
        &home.join(".seiri"),
        &codex,
        &home.join(".agents"),
        &home.join(".claude"),
        &home,
    )
    .map_err(|error| error.to_string())?;
    Ok((roots, codex, source))
}
#[tauri::command]
pub async fn preview_codex_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    name: String,
) -> Result<Preview, String> {
    let (roots, codex, source) = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        cache.invalidate();
        let draft = activation_apply::prepare_codex_with_vault(
            store,
            roots,
            &name,
            DEFAULT_SKILL_MODE,
            Arc::new(NativeSecretStore),
        );
        let activation = cache
            .replace_codex(draft)
            .map_err(|error| error.to_string())?;
        Ok(Preview {
            profile: name,
            rows: Vec::new(),
            tool_rules_deferred: false,
            activation,
            codex_home: codex.to_string_lossy().into_owned(),
            codex_home_source: source,
        })
    })
    .await
}
#[tauri::command]
pub async fn apply_codex_activation(
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    token: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let cache = Arc::clone(&activation.0);
    run(&state, move |store| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        let plan = cache
            .take_codex(&token)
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
pub async fn undo_codex_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    transaction_id: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let (roots, _, _) = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::undo_codex_with_vault(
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
pub async fn recover_codex_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    acknowledged: bool,
) -> Result<(), String> {
    let (roots, _, _) = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::recover_codex_with_vault(roots, acknowledged, Arc::new(NativeSecretStore))
            .map_err(|error| error.to_string())
    })
    .await
}
#[tauri::command]
pub async fn release_codex_mcp_ownership(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    acknowledged: bool,
) -> Result<(), String> {
    let (roots, _, _) = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run(&state, move |_| {
        cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .invalidate();
        activation_apply::release_codex_mcp_with_vault(
            roots,
            acknowledged,
            Arc::new(NativeSecretStore),
        )
        .map_err(|error| error.to_string())
    })
    .await
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn codex_home_requires_absolute_environment_path() {
        let home = Path::new("/home/test");
        assert_eq!(
            codex_home(home, None).unwrap(),
            (home.join(".codex"), "default")
        );
        assert_eq!(
            codex_home(home, Some("/other/codex".into())).unwrap(),
            (PathBuf::from("/other/codex"), "environment")
        );
        assert!(codex_home(home, Some("relative".into())).is_err());
        assert!(codex_home(home, Some("".into())).is_err());
    }
}
