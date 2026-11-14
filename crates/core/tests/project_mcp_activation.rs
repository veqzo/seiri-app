//! Project MCP servers in `~/.claude.json` `projects.<key>.mcpServers` (ADR 0027) with
//! synthetic files and an injected vault only. The key form is verified on Windows, so
//! the writing tests run there and the other systems must block.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]
use seiri_core::{
    activation_apply::{self, ActivationError, DEFAULT_SKILL_MODE},
    backup_crypto::{BackupKeyError, BackupKeys},
    mcp::{
        McpLibrary, SecretCleanupError, SecretReadError, SecretReader, SecretStore,
        SecretWriteError,
    },
    profile_store::ProfileStore,
    project_store::ProjectStore,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use zeroize::Zeroizing;

const SECRET: &str = "sk-fixture-secret-7731";

#[derive(Default)]
struct FakeVault {
    secrets: Mutex<BTreeMap<String, Vec<u8>>>,
    key: Mutex<Option<[u8; 32]>>,
    locked: AtomicBool,
}
impl SecretStore for &FakeVault {
    fn put_new(&mut self, id: &str, bytes: &[u8]) -> Result<(), SecretWriteError> {
        self.secrets
            .lock()
            .unwrap()
            .insert(id.into(), bytes.to_vec());
        Ok(())
    }
    fn delete(&mut self, id: &str) -> Result<(), SecretCleanupError> {
        self.secrets.lock().unwrap().remove(id);
        Ok(())
    }
}
impl SecretReader for FakeVault {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        let secrets = self.secrets.lock().unwrap();
        secrets
            .get(id)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(SecretReadError)
    }
}
impl BackupKeys for FakeVault {
    fn backup_key(&self, create: bool) -> Result<Zeroizing<[u8; 32]>, BackupKeyError> {
        if self.locked.load(Ordering::Relaxed) {
            return Err(BackupKeyError);
        }
        let mut key = self.key.lock().unwrap();
        if key.is_none() && create {
            *key = Some([7; 32]);
        }
        key.map(Zeroizing::new).ok_or(BackupKeyError)
    }
}

struct Fixture {
    root: PathBuf,
    project: String,
    key: String,
    vault: Arc<FakeVault>,
}
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-project-mcp-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("home/.claude")).unwrap();
        fs::create_dir_all(root.join("work/app")).unwrap();
        let store = ProjectStore::new(root.join("home/.seiri"), root.join("home"));
        let project = store.register(&root.join("work/app")).unwrap().id;
        let text = root.join("work/app").to_string_lossy().replace('\\', "/");
        let mut key = text.trim_start_matches("//?/").to_owned();
        if key.as_bytes().get(1) == Some(&b':') {
            key[..1].make_ascii_uppercase();
        }
        let f = Self {
            root,
            project,
            key,
            vault: Arc::default(),
        };
        for (name, fields) in [
            ("a", "mcp=['alpha']"),
            ("b", "mcp=['beta']"),
            ("both", "mcp=['alpha', 'beta']"),
            ("empty", ""),
        ] {
            f.profile(name, fields);
            f.global_profile(name, fields);
        }
        f
    }
    fn home(&self) -> PathBuf {
        self.root.join("home")
    }
    fn seiri(&self) -> PathBuf {
        self.home().join(".seiri")
    }
    fn claude(&self) -> PathBuf {
        self.home().join(".claude")
    }
    fn config(&self) -> PathBuf {
        self.home().join(".claude.json")
    }
    fn store(&self) -> ProjectStore {
        ProjectStore::new(self.seiri(), self.home())
    }
    fn profile(&self, name: &str, fields: &str) {
        let path = self
            .seiri()
            .join(format!("projects/{}/profiles/{name}.toml", self.project));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            format!("name='{name}'\nscope='project'\ntargets=['claude']\n{fields}"),
        )
        .unwrap();
    }
    fn global_profile(&self, name: &str, fields: &str) {
        let path = self.seiri().join(format!("profiles/{name}.toml"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            format!("name='{name}'\nscope='global'\ntargets=['claude']\n{fields}"),
        )
        .unwrap();
    }
    /// The whole file with the given project member.
    fn config_with(&self, member: &str) -> String {
        format!(
            "{{\n  \"numStartups\": 3,\n  \"mcpServers\": {{\n    \"g\": {{\"command\": \"x\"}}\n  }},\n  \"projects\": {{\n    \"{}\": {member},\n    \"C:/other\": {{}}\n  }}\n}}\n",
            self.key
        )
    }
    fn original(&self) -> String {
        self.config_with("{\n      \"allowedTools\": [],\n      \"hasTrust\": true\n    }")
    }
    /// Imports `alpha` (with a secret) and `beta` into the library, then writes `config`.
    fn library(&self, config: &str) {
        fs::write(
            self.config(),
            serde_json::to_vec(&json!({"mcpServers": {
                "alpha": {"command": "npx", "args": ["alpha"], "env": {"TOKEN": SECRET}},
                "beta": {"type": "http", "url": "https://beta.example"},
            }}))
            .unwrap(),
        )
        .unwrap();
        let mut store = &*self.vault;
        let report = McpLibrary::new(self.seiri())
            .import_claude(&self.home(), &mut store)
            .unwrap();
        assert_eq!(report.imported, 2);
        self.write(config);
    }
    fn draft(&self, name: &str) -> activation_apply::Draft {
        activation_apply::prepare_project_with_vault(
            &self.store(),
            &self.project,
            &self.seiri(),
            &self.claude(),
            name,
            self.vault.clone(),
        )
    }
    fn apply(&self, name: &str) -> String {
        let draft = self.draft(name);
        assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
        draft
            .plan
            .unwrap()
            .apply_project(&self.store(), &self.seiri(), &self.claude(), true)
            .unwrap()
            .id
    }
    fn undo(&self, id: &str) -> Result<(), ActivationError> {
        activation_apply::undo_project_with_vault(
            &self.store(),
            &self.project,
            &self.seiri(),
            &self.claude(),
            id,
            true,
            self.vault.clone(),
        )
        .map(|_| ())
    }
    fn apply_global(&self, name: &str) -> String {
        let draft = activation_apply::prepare_with_vault(
            &ProfileStore::new(self.seiri()),
            &self.seiri(),
            &self.claude(),
            name,
            DEFAULT_SKILL_MODE,
            self.vault.clone(),
        );
        assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
        draft
            .plan
            .unwrap()
            .apply(
                &ProfileStore::new(self.seiri()),
                &self.seiri(),
                &self.claude(),
                true,
            )
            .unwrap()
            .id
    }
    fn undo_global(&self, id: &str) -> Result<(), ActivationError> {
        activation_apply::undo_with_vault(
            &self.seiri(),
            &self.claude(),
            id,
            true,
            self.vault.clone(),
        )
        .map(|_| ())
    }
    fn read(&self) -> String {
        fs::read_to_string(self.config()).unwrap()
    }
    fn write(&self, text: &str) {
        fs::write(self.config(), text).unwrap();
    }
    fn member(&self, text: &str) -> Value {
        serde_json::from_str::<Value>(text).unwrap()["projects"][&self.key].clone()
    }
    fn blockers(&self, name: &str) -> Vec<String> {
        let draft = self.draft(name);
        assert!(draft.plan.is_none());
        draft.view.blockers
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self
            .root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-project-mcp-"));
        fs::remove_dir_all(&self.root).unwrap();
    }
}

/// Every file below `dir`, read as bytes.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    out
}
fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

/// The UI reads `rows`, `toolRulesDeferred` and `activation.*` from the preview;
/// a flat plan view made the preview crash the window.
#[test]
fn the_project_preview_has_the_shape_the_ui_reads() {
    let f = Fixture::new();
    f.library(&f.original());
    let view = activation_apply::PlanCache::default()
        .replace(f.draft("a"))
        .unwrap();
    let json = serde_json::to_value(activation_apply::ProjectPreview::new("a", view)).unwrap();
    assert_eq!(json["profile"], "a");
    assert_eq!(json["rows"], json!([]));
    assert_eq!(json["toolRulesDeferred"], false);
    let activation = &json["activation"];
    for list in ["blockers", "changes", "settings", "mcp", "shadowing"] {
        assert!(activation[list].is_array(), "{list}");
    }
    for field in ["token", "activeProfile", "undoTransaction"] {
        assert!(activation.get(field).is_some(), "{field}");
    }
    assert!(activation["recoveryRequired"].is_boolean());
    assert!(activation["runningSessions"].is_number());
}

#[cfg(not(windows))]
#[test]
fn other_systems_block_project_mcp_servers() {
    let f = Fixture::new();
    f.library(&f.original());
    assert_eq!(f.blockers("a"), [ActivationError::ProjectMcpOs.to_string()]);
    assert_eq!(f.read(), f.original());
    assert!(f.draft("empty").plan.is_some());
}

#[cfg(windows)]
#[test]
fn activates_into_an_existing_member_and_restores_every_byte() {
    let f = Fixture::new();
    let original = f.original();
    f.library(&original);
    let draft = f.draft("a");
    let shown = serde_json::to_string(&draft.view).unwrap();
    assert!(!shown.contains(SECRET) && !shown.contains("TOKEN") && !shown.contains("npx"));
    assert_eq!(draft.view.mcp.len(), 1);
    assert_eq!(
        (draft.view.mcp[0].name.as_str(), draft.view.mcp[0].action),
        ("alpha", "add")
    );
    assert!(draft
        .view
        .changes
        .iter()
        .any(|change| change.target == "~/.claude.json · project mcpServers"));
    f.apply("a");
    let a = f.read();
    let member = f.member(&a);
    assert_eq!(member["mcpServers"]["alpha"]["env"]["TOKEN"], SECRET);
    assert_eq!(member["mcpServers"]["alpha"]["type"], "stdio");
    assert_eq!(member["hasTrust"], true);
    assert_eq!(member["allowedTools"], json!([]));
    let whole: Value = serde_json::from_str(&a).unwrap();
    assert_eq!(whole["mcpServers"], json!({"g": {"command": "x"}}));
    assert_eq!(whole["numStartups"], 3);
    assert_eq!(whole["projects"]["C:/other"], json!({}));
    f.apply("b");
    let b = f.member(&f.read());
    assert!(b["mcpServers"].get("alpha").is_none() && b["mcpServers"].get("beta").is_some());
    f.apply("a");
    assert_eq!(f.read(), a);
    f.apply("empty");
    assert_eq!(f.read(), original, "A to none is byte-identical");
    assert!(f.draft("empty").view.changes.is_empty());

    let state = fs::read(
        f.seiri()
            .join(format!("projects/{}/activation-state.json", f.project)),
    )
    .unwrap();
    let stored = files(&f.seiri().join("backups"));
    assert!(!stored.is_empty());
    for (path, bytes) in stored
        .iter()
        .chain([(PathBuf::from("state"), state)].iter())
    {
        assert!(!contains(bytes, SECRET), "{path:?}");
        assert!(!contains(bytes, "numStartups"), "{path:?}");
    }
}

#[cfg(windows)]
#[test]
fn a_missing_member_or_file_blocks_without_creating_anything() {
    let f = Fixture::new();
    let without = "{\n  \"projects\": {\n    \"C:/other\": {}\n  }\n}\n";
    f.library(without);
    let blocked = [ActivationError::ProjectMcpMember.to_string()];
    assert_eq!(f.blockers("a"), blocked);
    assert_eq!(f.read(), without);
    f.write("{\"numStartups\": 1}");
    assert_eq!(f.blockers("a"), blocked);
    assert_eq!(f.read(), "{\"numStartups\": 1}");
    fs::remove_file(f.config()).unwrap();
    assert_eq!(f.blockers("a"), blocked);
    assert!(!f.config().exists());
    assert!(blocked[0].contains("Open the project once in Claude Code"));
    f.write(&f.original());
    assert!(f.draft("a").plan.is_some());
}

#[cfg(windows)]
#[test]
fn a_prefix_or_parent_path_does_not_match() {
    let f = Fixture::new();
    let parent = f.key.rsplit_once('/').unwrap().0;
    let config = format!(
        "{{\"projects\":{{\"{}/sub\":{{}},\"{parent}\":{{}},\"{}x\":{{}}}}}}",
        f.key, f.key
    );
    f.library(&config);
    assert_eq!(
        f.blockers("a"),
        [ActivationError::ProjectMcpMember.to_string()]
    );
    assert_eq!(f.read(), config);
}

#[cfg(windows)]
#[test]
fn case_variants_that_all_match_block_while_one_case_insensitive_match_works() {
    let f = Fixture::new();
    let lower = f.key.to_lowercase();
    assert_ne!(lower, f.key);
    let config = format!("{{\"projects\":{{\"{}\":{{}},\"{lower}\":{{}}}}}}", f.key);
    f.library(&config);
    assert_eq!(
        f.blockers("a"),
        [ActivationError::ProjectMcpAmbiguous.to_string()]
    );
    assert_eq!(f.read(), config);
    f.write(&format!("{{\"projects\":{{\"{lower}\":{{}}}}}}"));
    f.apply("a");
    let text = f.read();
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["projects"][&lower]["mcpServers"]["alpha"]
            ["command"],
        "npx"
    );
}

#[cfg(windows)]
#[test]
fn escaped_duplicates_and_duplicate_members_block() {
    let f = Fixture::new();
    let escaped = format!("\\u0043{}", &f.key[1..]);
    let key = &f.key;
    f.library("{}");
    for config in [
        format!("{{\"projects\":{{\"{key}\":{{}},\"{escaped}\":{{}}}}}}"),
        format!("{{\"projects\":{{\"{key}\":{{}}}},\"projects\":{{}}}}"),
        format!("{{\"projects\":{{\"{key}\":{{\"mcpServers\":{{}},\"mcpServers\":{{}}}}}}}}"),
        format!("{{\"projects\":{{\"{key}\":{{\"mcpServers\":{{\"z\":{{}},\"z\":{{}}}}}}}}}}"),
        format!("{{\"projects\":{{\"{key}\":{{\"mcpServers\":[]}}}}}}"),
    ] {
        f.write(&config);
        assert_eq!(f.blockers("a"), [ActivationError::McpFile.to_string()]);
        assert_eq!(f.read(), config);
    }
}

#[cfg(windows)]
#[test]
fn a_taken_over_server_gets_its_baseline_back() {
    let f = Fixture::new();
    let original = f.config_with(
        "{\"mcpServers\":{\"alpha\":{\"command\":\"mine\"},\"zeta\":{\"url\":\"u\"}},\"hasTrust\":true}",
    );
    f.library(&original);
    let draft = f.draft("both");
    let rows: Vec<_> = draft
        .view
        .mcp
        .iter()
        .map(|row| (row.name.as_str(), row.action))
        .collect();
    assert_eq!(rows, [("alpha", "replace"), ("beta", "add")]);
    f.apply("both");
    let taken = f.member(&f.read());
    assert_eq!(taken["mcpServers"]["alpha"]["command"], "npx");
    assert_eq!(taken["mcpServers"]["zeta"]["url"], "u");
    f.apply("b");
    assert_eq!(
        f.member(&f.read())["mcpServers"]["alpha"],
        json!({"command": "mine"})
    );
    f.apply("empty");
    assert_eq!(f.read(), original);
}

#[cfg(windows)]
#[test]
fn an_edited_server_is_released_and_blocks_undo() {
    let f = Fixture::new();
    f.library(&f.original());
    let id = f.apply("a");
    let edited = f.read().replace("\"npx\"", "\"node\"");
    f.write(&edited);
    assert_eq!(f.undo(&id), Err(ActivationError::Conflict));
    let draft = f.draft("empty");
    assert_eq!(draft.view.mcp[0].action, "released");
    assert!(draft.view.mcp[0].changed_outside);
    f.apply("empty");
    assert_eq!(f.read(), edited);
}

#[cfg(windows)]
#[test]
fn each_undo_changes_only_its_own_scope() {
    let f = Fixture::new();
    let original = f.original();
    f.library(&original);
    let project = f.apply("a");
    let global = f.apply_global("b");
    let both = f.read();
    assert!(serde_json::from_str::<Value>(&both).unwrap()["mcpServers"]["beta"].is_object());

    // The file changed since the project transaction: a server-level undo.
    f.undo(&project).unwrap();
    let after = f.read();
    assert_eq!(f.member(&after), f.member(&original));
    assert!(serde_json::from_str::<Value>(&after).unwrap()["mcpServers"]["beta"].is_object());

    f.apply("a");
    f.undo_global(&global).unwrap();
    let after = f.read();
    let whole: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(whole["mcpServers"], json!({"g": {"command": "x"}}));
    assert_eq!(f.member(&after)["mcpServers"]["alpha"]["command"], "npx");
    assert_eq!(f.member(&after)["hasTrust"], true);
}

#[cfg(windows)]
#[test]
fn the_same_server_name_in_both_scopes_is_independent() {
    let f = Fixture::new();
    f.library(&f.original());
    f.apply_global("a");
    f.apply("a");
    let text = f.read();
    let whole: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(whole["mcpServers"]["alpha"]["command"], "npx");
    assert_eq!(f.member(&text)["mcpServers"]["alpha"]["command"], "npx");
    f.apply("empty");
    let text = f.read();
    let whole: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(whole["mcpServers"]["alpha"]["command"], "npx");
    assert!(f.member(&text).get("mcpServers").is_none());
    f.apply("a");
    f.apply_global("empty");
    let text = f.read();
    let whole: Value = serde_json::from_str(&text).unwrap();
    assert!(whole["mcpServers"].get("alpha").is_none());
    assert_eq!(f.member(&text)["mcpServers"]["alpha"]["command"], "npx");
}

#[cfg(windows)]
#[test]
fn releasing_mcp_ownership_covers_the_global_and_the_project_state() {
    let f = Fixture::new();
    f.library(&f.original());
    f.apply_global("b");
    f.apply("a");
    let written = f.read();
    let release = |acknowledged| {
        activation_apply::release_mcp_with_vault(
            &f.seiri(),
            &f.claude(),
            acknowledged,
            f.vault.clone(),
        )
    };
    assert_eq!(release(true), Err(ActivationError::Conflict), "key works");
    *f.vault.key.lock().unwrap() = None;
    let draft = f.draft("empty");
    assert_eq!(draft.view.blockers, [ActivationError::Keyring.to_string()]);
    release(true).unwrap();
    assert_eq!(f.read(), written, "the file stays");
    let draft = f.draft("empty");
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    assert!(draft.view.mcp.is_empty());
    f.apply("empty");
    f.apply_global("empty");
    assert_eq!(f.read(), written);
    f.apply("b");
    assert!(f.vault.key.lock().unwrap().is_some(), "new key");
}

#[cfg(windows)]
#[test]
fn errors_and_blockers_never_show_values_or_file_content() {
    let f = Fixture::new();
    f.library(&f.original());
    f.apply("a");
    f.write("{\"hasTrust\": \"secret-content\", \"hasTrust\": 1}");
    let blockers = f.blockers("a");
    f.vault.locked.store(true, Ordering::Relaxed);
    f.write(&f.original());
    let draft = f.draft("a");
    let mut shown = serde_json::to_string(&draft.view).unwrap();
    shown.push_str(&blockers.concat());
    shown.push_str(&format!("{:?}", draft.view.blockers));
    for secret in [SECRET, "secret-content", "TOKEN", "npx"] {
        assert!(!shown.contains(secret), "{secret}");
    }
}

fn identity(folder: &Path) -> (u64, u64) {
    use cap_fs_ext::MetadataExt;
    let dir = cap_std::fs::Dir::open_ambient_dir(folder, cap_std::ambient_authority()).unwrap();
    let metadata = dir.dir_metadata().unwrap();
    (metadata.dev(), metadata.ino())
}

#[cfg(windows)]
impl Fixture {
    fn app(&self) -> PathBuf {
        self.root.join("work/app")
    }
    fn marker(&self) -> PathBuf {
        self.seiri().join("backup-key-in-use")
    }
    fn lose_key(&self) {
        *self.vault.key.lock().unwrap() = None;
    }
    fn move_away(&self, folder: &str) {
        fs::rename(
            self.root.join(folder),
            self.root.join(format!("{folder}-moved")),
        )
        .unwrap();
    }
    fn move_back(&self, folder: &str) {
        fs::rename(
            self.root.join(format!("{folder}-moved")),
            self.root.join(folder),
        )
        .unwrap();
    }
    fn release_mcp(&self) -> Result<(), ActivationError> {
        activation_apply::release_mcp_with_vault(
            &self.seiri(),
            &self.claude(),
            true,
            self.vault.clone(),
        )
    }
    fn release_project(&self, id: &str) -> Result<(), ActivationError> {
        activation_apply::release_project(&self.seiri(), &self.claude(), id, true)
    }
    fn global_draft(&self, name: &str) -> activation_apply::Draft {
        activation_apply::prepare_with_vault(
            &ProfileStore::new(self.seiri()),
            &self.seiri(),
            &self.claude(),
            name,
            DEFAULT_SKILL_MODE,
            self.vault.clone(),
        )
    }
    /// Leaves the apply of `id` pending, as after a crash before the completion marker.
    fn make_pending(&self, id: &str) {
        fs::remove_file(
            self.seiri()
                .join("backups")
                .join(id)
                .join("activation/completed"),
        )
        .unwrap();
        let pointer = json!({"id": id, "project": self.project, "identity": identity(&self.app())});
        fs::write(
            self.seiri().join("activation-pending.json"),
            serde_json::to_vec(&pointer).unwrap(),
        )
        .unwrap();
    }
}

#[cfg(windows)]
#[test]
fn project_release_clears_a_pending_mcp_record_when_the_folder_is_gone() {
    for key_present in [true, false] {
        let f = Fixture::new();
        f.library(&f.original());
        let id = f.apply("a");
        let manifest = f
            .seiri()
            .join("backups")
            .join(&id)
            .join("activation/manifest.json");
        let manifest: Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
        assert_eq!(manifest["version"], 7);
        f.make_pending(&id);
        let written = f.read();
        f.move_away("work/app");
        if !key_present {
            f.lose_key();
        }
        assert_eq!(
            activation_apply::recover_with_vault(&f.seiri(), &f.claude(), true, f.vault.clone()),
            Err(ActivationError::RecoveryRequired)
        );
        f.release_project(&f.project).unwrap();
        assert!(!f.seiri().join("activation-pending.json").exists());
        assert_eq!(f.read(), written, "~/.claude.json is never changed");
        let draft = f.global_draft("empty");
        assert!(!draft.view.recovery_required && draft.plan.is_some());
    }
}

#[cfg(windows)]
#[test]
fn mcp_release_needs_only_projects_with_mcp_ownership_and_has_a_way_out() {
    let f = Fixture::new();
    f.library(&f.original());
    let other = f.root.join("work/other");
    fs::create_dir_all(&other).unwrap();
    let second = f.store().register(&other).unwrap().id;
    let plain = f
        .seiri()
        .join(format!("projects/{second}/profiles/plain.toml"));
    fs::create_dir_all(plain.parent().unwrap()).unwrap();
    fs::write(
        plain,
        "name='plain'\nscope='project'\ntargets=['claude']\n[settings.claude]\nmodel='sonnet'\n",
    )
    .unwrap();
    let draft = activation_apply::prepare_project_with_vault(
        &f.store(),
        &second,
        &f.seiri(),
        &f.claude(),
        "plain",
        f.vault.clone(),
    );
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    draft
        .plan
        .unwrap()
        .apply_project(&f.store(), &f.seiri(), &f.claude(), true)
        .unwrap();
    f.apply_global("b");
    f.apply("a");
    f.lose_key();
    f.move_away("work/app");
    f.move_away("work/other");

    // The project with MCP ownership fails closed; the plain project does not matter.
    assert_eq!(f.release_mcp(), Err(ActivationError::ProjectUnavailable));
    assert!(f.marker().exists());
    f.release_project(&f.project).unwrap();
    f.release_mcp().unwrap();
    assert!(!f.marker().exists());
}

#[cfg(windows)]
#[test]
fn an_interrupted_mcp_release_keeps_the_marker_and_the_rerun_completes() {
    let f = Fixture::new();
    f.library(&f.original());
    f.apply_global("b");
    f.apply("a");
    let written = f.read();
    f.lose_key();
    f.move_away("work/app");
    // The global state is released first, then the unavailable project stops the run.
    assert_eq!(f.release_mcp(), Err(ActivationError::ProjectUnavailable));
    assert!(f.marker().exists());
    let draft = f.global_draft("b");
    let result =
        draft
            .plan
            .unwrap()
            .apply(&ProfileStore::new(f.seiri()), &f.seiri(), &f.claude(), true);
    assert_eq!(result.err(), Some(ActivationError::Keyring));
    assert!(f.vault.key.lock().unwrap().is_none(), "no second key");
    f.move_back("work/app");
    f.release_mcp().unwrap();
    assert!(!f.marker().exists());
    assert_eq!(f.read(), written);
    f.apply("empty");
    f.apply("b");
    assert!(f.vault.key.lock().unwrap().is_some(), "new key afterwards");
}

#[cfg(windows)]
#[test]
fn project_keys_fold_ascii_case_only() {
    let f = Fixture::new();
    let kelvin = f
        .key
        .replacen('k', "\u{212A}", 1)
        .replacen('K', "\u{212A}", 1);
    assert_ne!(kelvin, f.key);
    let config = format!("{{\"projects\":{{\"{kelvin}\":{{}}}}}}");
    f.library(&config);
    assert_eq!(
        f.blockers("a"),
        [ActivationError::ProjectMcpMember.to_string()]
    );
    assert_eq!(f.read(), config);
}
