use crate::profiles::{run, ProfileState};
use seiri_core::library::Kind;
use serde::Serialize;
use tauri::Manager;

#[derive(Serialize)]
pub struct ItemSummary {
    kind: &'static str,
    name: String,
    bytes: usize,
}
#[derive(Serialize)]
pub struct Listing {
    items: Vec<ItemSummary>,
    rejected: usize,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    imported: usize,
    conflicts: usize,
    rejected: usize,
    failed: usize,
    source_missing: bool,
}

#[tauri::command]
pub async fn list_library(state: tauri::State<'_, ProfileState>) -> Result<Listing, String> {
    run(&state, |store| {
        store
            .library()
            .list()
            .map(|listing| Listing {
                items: listing
                    .items
                    .into_iter()
                    .map(|item| ItemSummary {
                        kind: item.kind.as_str(),
                        name: item.name,
                        bytes: item.bytes,
                    })
                    .collect(),
                rejected: listing.rejected,
            })
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn preview_library_item(
    state: tauri::State<'_, ProfileState>,
    kind: String,
    name: String,
) -> Result<String, String> {
    run(&state, move |store| {
        store
            .library()
            .preview(
                Kind::parse(&kind).map_err(|error| error.to_string())?,
                &name,
            )
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn import_claude_library(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
) -> Result<Report, String> {
    let source = app
        .path()
        .home_dir()
        .map_err(|_| "The home directory is unavailable.".to_string())?
        .join(".claude");
    run(&state, move |store| {
        store
            .library()
            .import_claude(&source)
            .map(|report| Report {
                imported: report.imported,
                conflicts: report.conflicts,
                rejected: report.rejected,
                failed: report.failed,
                source_missing: report.source_missing,
            })
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn import_claude_mcp(
    app: tauri::AppHandle,
    state: tauri::State<'_, ProfileState>,
) -> Result<seiri_core::mcp::ImportReport, String> {
    let home = app
        .path()
        .home_dir()
        .map_err(|_| "The home directory is unavailable.".to_string())?;
    run(&state, move |store| {
        store
            .library()
            .mcp()
            .import_claude(&home, &mut seiri_core::mcp::NativeSecretStore)
            .map_err(|error| error.to_string())
    })
    .await
}
