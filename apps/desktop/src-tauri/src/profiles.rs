use seiri_core::{
    profile_store::ProfileStore,
    profiles::{ProfileReferences, ProfileSummary},
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub struct ProfileState(Arc<Mutex<ProfileStore>>);
impl ProfileState {
    pub fn new(root: PathBuf) -> Self {
        Self(Arc::new(Mutex::new(ProfileStore::new(root))))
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

pub(crate) async fn run<T: Send + 'static>(
    state: &ProfileState,
    operation: impl FnOnce(&ProfileStore) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let store = Arc::clone(&state.0);
    tauri::async_runtime::spawn_blocking(move || {
        let store = store
            .lock()
            .map_err(|_| "Profile storage is unavailable. Restart Seiri.".to_string())?;
        operation(&store)
    })
    .await
    .map_err(|_| "Profile storage is unavailable. Restart Seiri.".to_string())?
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct References {
    #[serde(default)]
    mcp: Vec<String>,
    skills: Vec<String>,
    agents: Vec<String>,
    commands: Vec<String>,
    instructions: Option<String>,
}
impl From<ProfileReferences> for References {
    fn from(value: ProfileReferences) -> Self {
        Self {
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
    name: String,
) -> Result<References, String> {
    run(&state, move |store| {
        store
            .load(&name)
            .map(|document| document.summary().references().into())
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
    name: String,
) -> Result<Estimate, String> {
    run(&state, move |store| {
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
    name: String,
    expected: References,
    references: References,
) -> Result<Summary, String> {
    run(&state, move |store| {
        store
            .save_references(&name, &expected.into(), &references.into())
            .map(Summary::from)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn list_profiles(state: tauri::State<'_, ProfileState>) -> Result<Listing, String> {
    run(&state, |store| {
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
    name: String,
) -> Result<Summary, String> {
    run(&state, move |store| {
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
    name: String,
    new_name: String,
) -> Result<Summary, String> {
    run(&state, move |store| {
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
    name: String,
    new_name: String,
) -> Result<Summary, String> {
    run(&state, move |store| {
        store
            .duplicate(&name, &new_name)
            .map(Summary::from)
            .map_err(|error| error.to_string())
    })
    .await
}
