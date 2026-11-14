//! Project commands (ADR 0027). IPC carries project IDs only; folder paths come from the
//! native dialog in this process and are never accepted from the webview.
use crate::{
    activation::{home, ActivationState, CACHE_ERROR},
    profiles::{run_in, ProfileState},
};
use seiri_core::{
    activation_apply::{self, ActivationError, ProjectPreview},
    project_store::{ProjectStore, ProjectSummary},
};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri_plugin_dialog::DialogExt;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    id: String,
    name: String,
    /// For display only; the webview never sends it back.
    path: String,
    available: bool,
    active_profile: Option<String>,
    /// The activation state of this project cannot be read.
    state_unavailable: bool,
    pending: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    projects: Vec<Project>,
    skipped: usize,
    global_profile: Option<String>,
    global_pending: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    backup_id: String,
}

struct Roots {
    seiri: PathBuf,
    claude: PathBuf,
}
fn roots(app: &tauri::AppHandle) -> Result<Roots, String> {
    let home = home(app)?;
    Ok(Roots {
        seiri: home.join(".seiri"),
        claude: home.join(".claude"),
    })
}

fn project(roots: &Roots, summary: ProjectSummary, pending: Option<&Option<String>>) -> Project {
    let state = activation_apply::active_profile(&roots.seiri, &roots.claude, Some(&summary.id));
    Project {
        pending: pending.is_some_and(|scope| scope.as_deref() == Some(summary.id.as_str())),
        id: summary.id,
        name: summary.name,
        path: summary.path.display().to_string(),
        available: summary.available,
        state_unavailable: state.is_err(),
        active_profile: state.ok().flatten(),
    }
}

/// Opens the native folder dialog off the main thread. `None` means the user cancelled.
async fn pick_folder(app: &tauri::AppHandle) -> Result<Option<PathBuf>, String> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Choose the project folder")
            .blocking_pick_folder()
            .map(|folder| {
                folder
                    .into_path()
                    .map_err(|_| "Seiri supports only local project folders.".to_string())
            })
            .transpose()
    })
    .await
    .map_err(|_| "The folder dialog is unavailable. Restart Seiri.".to_string())?
}

fn invalidate(activation: &ActivationState) -> Result<(), String> {
    activation
        .0
        .lock()
        .map_err(|_| CACHE_ERROR.to_string())?
        .invalidate();
    Ok(())
}

#[tauri::command]
pub async fn list_projects(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
) -> Result<Listing, String> {
    let roots = roots(&app)?;
    run_in(&state, None, move |_, projects| {
        let listing = projects.list().map_err(|error| error.to_string())?;
        let pending = activation_apply::pending_scope(&roots.seiri, &roots.claude)
            .map_err(|error| error.to_string())?;
        let global_profile = activation_apply::active_profile(&roots.seiri, &roots.claude, None)
            .map_err(|error| error.to_string())?;
        Ok(Listing {
            projects: listing
                .projects
                .into_iter()
                .map(|summary| project(&roots, summary, pending.as_ref()))
                .collect(),
            skipped: listing.skipped,
            global_profile,
            global_pending: matches!(pending, Some(None)),
        })
    })
    .await
}

async fn change_folder(
    app: tauri::AppHandle,
    state: &ProfileState,
    change: impl FnOnce(&ProjectStore, &Path) -> Result<ProjectSummary, String> + Send + 'static,
) -> Result<Option<Project>, String> {
    let roots = roots(&app)?;
    let Some(folder) = pick_folder(&app).await? else {
        return Ok(None);
    };
    run_in(state, None, move |_, projects| {
        let summary = change(projects, &folder)?;
        Ok(Some(project(&roots, summary, None)))
    })
    .await
}

#[tauri::command]
pub async fn register_project(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
) -> Result<Option<Project>, String> {
    change_folder(app, &state, |projects, folder| {
        projects.register(folder).map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn relink_project(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    project: String,
) -> Result<Option<Project>, String> {
    change_folder(app, &state, move |projects, folder| {
        projects
            .relink(&project, folder)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn unregister_project(
    state: tauri::State<'_, ProfileState>,
    project: String,
) -> Result<(), String> {
    run_in(&state, None, move |_, projects| {
        projects
            .unregister(&project)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn preview_project_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    project: String,
    name: String,
) -> Result<ProjectPreview, String> {
    let roots = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run_in(&state, None, move |_, projects| {
        let mut cache = cache.lock().map_err(|_| CACHE_ERROR.to_string())?;
        cache.invalidate();
        let draft = activation_apply::prepare_project(
            projects,
            &project,
            &roots.seiri,
            &roots.claude,
            &name,
        );
        cache
            .replace(draft)
            .map(|view| ProjectPreview::new(&name, view))
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn apply_project_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    project: String,
    token: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let roots = roots(&app)?;
    let cache = Arc::clone(&activation.0);
    run_in(&state, None, move |_, projects| {
        let plan = cache
            .lock()
            .map_err(|_| CACHE_ERROR.to_string())?
            .take(&token)
            .map_err(|error| error.to_string())?;
        if plan.project() != Some(project.as_str()) {
            return Err(ActivationError::Conflict.to_string());
        }
        plan.apply_project(projects, &roots.seiri, &roots.claude, acknowledged)
            .map(|record| Receipt {
                backup_id: record.id,
            })
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn undo_project_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    project: String,
    transaction_id: String,
    acknowledged: bool,
) -> Result<Receipt, String> {
    let roots = roots(&app)?;
    invalidate(&activation)?;
    run_in(&state, None, move |_, projects| {
        activation_apply::undo_project(
            projects,
            &project,
            &roots.seiri,
            &roots.claude,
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
pub async fn release_project_activation(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
    activation: tauri::State<'_, ActivationState>,
    project: String,
    acknowledged: bool,
) -> Result<(), String> {
    let roots = roots(&app)?;
    invalidate(&activation)?;
    run_in(&state, None, move |_, _| {
        activation_apply::release_project(&roots.seiri, &roots.claude, &project, acknowledged)
            .map_err(|error| error.to_string())
    })
    .await
}
