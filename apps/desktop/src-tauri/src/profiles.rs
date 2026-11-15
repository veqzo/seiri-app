use seiri_core::{
    profile_store::ProfileStore,
    profiles::{AgentId, ProfileReferences, ProfileSummary},
    project_store::ProjectStore,
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// The global profile store and the project registry. One mutex serializes all profile
/// and project operations of this process; the core lock covers other processes.
pub struct ProfileState {
    global: Arc<Mutex<ProfileStore>>,
    pub(crate) projects: Arc<ProjectStore>,
}
impl ProfileState {
    pub fn new(root: PathBuf, home: PathBuf) -> Self {
        Self {
            global: Arc::new(Mutex::new(ProfileStore::new(root.clone()))),
            projects: Arc::new(ProjectStore::new(root, home)),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    name: String,
    scope: &'static str,
    targets: Vec<&'static str>,
    skills: usize,
    agents: usize,
    commands: usize,
    mcp: usize,
    instructions: usize,
}
impl From<ProfileSummary> for Summary {
    fn from(profile: ProfileSummary) -> Self {
        Self {
            name: profile.name,
            scope: profile.scope.as_str(),
            targets: profile
                .targets
                .into_iter()
                .map(|target| target.as_str())
                .collect(),
            skills: profile.skills.len(),
            agents: profile.agents.len(),
            commands: profile.commands.len(),
            mcp: profile.mcp.len(),
            instructions: usize::from(profile.instructions.is_some()),
        }
    }
}
#[derive(Serialize)]
pub struct Listing {
    profiles: Vec<Summary>,
    skipped: usize,
}

const STORE_ERROR: &str = "Profile storage is unavailable. Restart Seiri.";

pub(crate) async fn run<T: Send + 'static>(
    state: &ProfileState,
    operation: impl FnOnce(&ProfileStore) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    run_in(state, None, move |store, _| operation(store)).await
}

/// Runs `operation` on the global store, or on the store of the registered `project`.
pub(crate) async fn run_in<T: Send + 'static>(
    state: &ProfileState,
    project: Option<String>,
    operation: impl FnOnce(&ProfileStore, &ProjectStore) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let global = Arc::clone(&state.global);
    let projects = Arc::clone(&state.projects);
    tauri::async_runtime::spawn_blocking(move || {
        let store = global.lock().map_err(|_| STORE_ERROR.to_string())?;
        match project {
            None => operation(&store, &projects),
            Some(id) => {
                let scoped = projects.profiles(&id).map_err(|error| error.to_string())?;
                operation(&scoped, &projects)
            }
        }
    })
    .await
    .map_err(|_| STORE_ERROR.to_string())?
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct References {
    targets: Vec<String>,
    #[serde(default)]
    mcp: Vec<String>,
    skills: Vec<String>,
    agents: Vec<String>,
    commands: Vec<String>,
    instructions: Option<String>,
}
impl From<ProfileSummary> for References {
    fn from(summary: ProfileSummary) -> Self {
        let targets = summary
            .targets
            .iter()
            .map(|target| target.as_str().to_owned())
            .collect();
        let value = summary.references();
        Self {
            targets,
            mcp: value.mcp,
            skills: value.skills,
            agents: value.agents,
            commands: value.commands,
            instructions: value.instructions,
        }
    }
}
impl From<References> for ProfileReferences {
    fn from(value: References) -> Self {
        Self {
            mcp: value.mcp,
            skills: value.skills,
            agents: value.agents,
            commands: value.commands,
            instructions: value.instructions,
        }
    }
}

#[tauri::command]
pub async fn load_profile_references(
    state: tauri::State<'_, ProfileState>,
    project: Option<String>,
    name: String,
) -> Result<References, String> {
    run_in(&state, project, move |store, _| {
        store
            .load(&name)
            .map(|document| document.summary().clone().into())
            .map_err(|error| error.to_string())
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    startup: usize,
    on_call: usize,
    mcp_servers: usize,
    missing: usize,
}

#[tauri::command]
pub async fn estimate_profile_tokens(
    state: tauri::State<'_, ProfileState>,
    project: Option<String>,
    name: String,
) -> Result<Estimate, String> {
    run_in(&state, project, move |store, _| {
        let document = store.load(&name).map_err(|error| error.to_string())?;
        seiri_core::token_estimate::estimate(&store.library(), document.summary())
            .map(|estimate| Estimate {
                startup: estimate.startup,
                on_call: estimate.on_call,
                mcp_servers: estimate.mcp_servers,
                missing: estimate.missing.len(),
            })
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn save_profile_references(
    state: tauri::State<'_, ProfileState>,
    project: Option<String>,
    name: String,
    expected: References,
    references: References,
) -> Result<Summary, String> {
    run_in(&state, project, move |store, _| {
        let parse = |values: &[String]| {
            values
                .iter()
                .map(|value| AgentId::parse(value).ok_or_else(|| "Invalid target agent".to_owned()))
                .collect::<Result<Vec<_>, _>>()
        };
        let old_targets = parse(&expected.targets)?;
        let new_targets = parse(&references.targets)?;
        store
            .save_edit(
                &name,
                &expected.into(),
                &references.into(),
                Some((&old_targets, &new_targets)),
            )
            .map(Summary::from)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn list_profiles(
    state: tauri::State<'_, ProfileState>,
    project: Option<String>,
) -> Result<Listing, String> {
    run_in(&state, project, |store, _| {
        store
            .list()
            .map(|listing| Listing {
                profiles: listing.profiles.into_iter().map(Summary::from).collect(),
                skipped: listing.skipped,
            })
            .map_err(|error| error.to_string())
    })
    .await
}
#[tauri::command]
pub async fn create_profile(
    state: tauri::State<'_, ProfileState>,
    project: Option<String>,
    name: String,
) -> Result<Summary, String> {
    run_in(&state, project, move |store, _| {
        store
            .create(&name)
            .map(Summary::from)
            .map_err(|error| error.to_string())
    })
    .await
}
#[tauri::command]
pub async fn rename_profile(
    state: tauri::State<'_, ProfileState>,
    project: Option<String>,
    name: String,
    new_name: String,
) -> Result<Summary, String> {
    run_in(&state, project, move |store, _| {
        store
            .rename(&name, &new_name)
            .map(Summary::from)
            .map_err(|error| error.to_string())
    })
    .await
}
#[tauri::command]
pub async fn duplicate_profile(
    state: tauri::State<'_, ProfileState>,
    project: Option<String>,
    name: String,
    new_name: String,
) -> Result<Summary, String> {
    run_in(&state, project, move |store, _| {
        store
            .duplicate(&name, &new_name)
            .map(Summary::from)
            .map_err(|error| error.to_string())
    })
    .await
}
