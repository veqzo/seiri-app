//! MCP on/off (ADR 0026) with synthetic files and an injected vault only.
//! These tests never use the native keyring or an actual user home.
use seiri_core::{
    activation_apply::{self, ActivationError, DEFAULT_SKILL_MODE},
    backup_crypto::{BackupKeyError, BackupKeys},
    mcp::{
        McpLibrary, SecretCleanupError, SecretReadError, SecretReader, SecretStore,
        SecretWriteError,
    },
    profile_store::ProfileStore,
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
const ORIGINAL: &str = "{\n  \"numStartups\": 3,\n  \"projects\": {\n    \"/p\": {}\n  }\n}\n";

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
    vault: Arc<FakeVault>,
}
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-mcp-apply-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("seiri")).unwrap();
        fs::create_dir(root.join("claude")).unwrap();
        let f = Self {
            root,
            vault: Arc::default(),
        };
        f.profile("a", "mcp=['alpha']");
        f.profile("b", "mcp=['beta']");
        f.profile("both", "mcp=['alpha', 'beta']");
        f.profile("empty", "");
        f
    }
    fn seiri(&self) -> PathBuf {
        self.root.join("seiri")
    }
    fn claude(&self) -> PathBuf {
        self.root.join("claude")
    }
    fn config(&self) -> PathBuf {
        self.root.join(".claude.json")
    }
    fn profile(&self, name: &str, fields: &str) {
        let path = self.seiri().join(format!("profiles/{name}.toml"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            format!("name='{name}'\nscope='global'\ntargets=['claude']\n{fields}"),
        )
        .unwrap();
    }
    /// Imports `alpha` (with a secret) and `beta` into the library, then writes `config`.
    fn library(&self, config: Option<&str>) {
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
            .import_claude(&self.root, &mut store)
            .unwrap();
        assert_eq!(report.imported, 2);
        match config {
            Some(config) => fs::write(self.config(), config).unwrap(),
            None => fs::remove_file(self.config()).unwrap(),
        }
    }
    fn draft(&self, name: &str) -> activation_apply::Draft {
        activation_apply::prepare_with_vault(
            &ProfileStore::new(self.seiri()),
            &self.seiri(),
            &self.claude(),
            name,
            DEFAULT_SKILL_MODE,
            self.vault.clone(),
        )
    }
    fn try_apply(&self, name: &str) -> Result<String, ActivationError> {
        let draft = self.draft(name);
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
            .map(|record| record.id)
    }
    fn apply(&self, name: &str) -> String {
        self.try_apply(name).unwrap()
    }
    fn undo(&self, id: &str) -> Result<(), ActivationError> {
        activation_apply::undo_with_vault(
            &self.seiri(),
            &self.claude(),
            id,
            true,
            self.vault.clone(),
        )
        .map(|_| ())
    }
    fn read(&self) -> Option<String> {
        fs::read_to_string(self.config()).ok()
    }
    fn write(&self, text: &str) {
        fs::write(self.config(), text).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self
            .root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-mcp-apply-"));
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
fn server(text: &str, name: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text).unwrap()["mcpServers"]
        .get(name)
        .cloned()
}

#[test]
fn switches_none_a_b_a_none_byte_identical_without_plaintext_backups() {
    let f = Fixture::new();
    f.library(Some(ORIGINAL));
    let draft = f.draft("a");
    let shown = serde_json::to_string(&draft.view).unwrap();
    assert!(!shown.contains(SECRET) && !shown.contains("TOKEN"));
    assert_eq!(draft.view.mcp.len(), 1);
    assert_eq!(
        (draft.view.mcp[0].name.as_str(), draft.view.mcp[0].action),
        ("alpha", "add")
    );
    f.apply("a");
    let a = f.read().unwrap();
    assert_eq!(server(&a, "alpha").unwrap()["env"]["TOKEN"], SECRET);
    assert_eq!(server(&a, "alpha").unwrap()["type"], "stdio");
    assert_eq!(serde_json::from_str::<Value>(&a).unwrap()["numStartups"], 3);
    f.apply("b");
    let b = f.read().unwrap();
    assert!(server(&b, "alpha").is_none() && server(&b, "beta").is_some());
    f.apply("a");
    assert_eq!(f.read().unwrap(), a);
    f.apply("both");
    f.apply("a");
    assert_eq!(f.read().unwrap(), a);
    f.apply("empty");
    assert_eq!(f.read().unwrap(), ORIGINAL);
    assert!(f.draft("empty").view.changes.is_empty());

    let stored = files(&f.seiri().join("backups"));
    assert!(!stored.is_empty());
    let state = fs::read(f.seiri().join("activation-state.json")).unwrap();
    for (path, bytes) in stored
        .iter()
        .chain([(PathBuf::from("state"), state)].iter())
    {
        assert!(!contains(bytes, SECRET), "{path:?}");
        assert!(!contains(bytes, "numStartups"), "{path:?}");
    }
}

#[test]
fn a_missing_file_is_created_and_removed_again() {
    let f = Fixture::new();
    f.library(None);
    f.apply("a");
    assert!(server(&f.read().unwrap(), "alpha").is_some());
    f.apply("empty");
    assert_eq!(f.read(), None);
}

#[test]
fn a_foreign_server_is_taken_over_and_its_bytes_restored() {
    let f = Fixture::new();
    let foreign =
        "{\"mcpServers\":{\"alpha\":{\"command\":\"mine\"},\"zeta\":{\"url\":\"u\"}},\"x\":1}";
    f.library(Some(foreign));
    let draft = f.draft("both");
    let rows: Vec<_> = draft
        .view
        .mcp
        .iter()
        .map(|row| (row.name.as_str(), row.action))
        .collect();
    assert_eq!(rows, [("alpha", "replace"), ("beta", "add")]);
    f.apply("both");
    let taken = f.read().unwrap();
    assert_eq!(server(&taken, "alpha").unwrap()["command"], "npx");
    assert_eq!(server(&taken, "zeta").unwrap()["url"], "u");
    f.apply("b");
    assert_eq!(
        server(&f.read().unwrap(), "alpha").unwrap(),
        json!({"command": "mine"})
    );
    f.apply("empty");
    assert_eq!(f.read().unwrap(), foreign);
}

#[test]
fn undo_reverts_only_seiri_servers_after_a_claude_write() {
    let f = Fixture::new();
    f.library(Some(ORIGINAL));
    let id = f.apply("a");
    let touched = f
        .read()
        .unwrap()
        .replace("\"numStartups\": 3", "\"numStartups\": 4");
    f.write(&touched);
    f.undo(&id).unwrap();
    assert_eq!(f.read().unwrap(), ORIGINAL.replace('3', "4"));
}

#[test]
fn an_edited_server_is_released_and_blocks_undo() {
    let f = Fixture::new();
    f.library(Some(ORIGINAL));
    let id = f.apply("a");
    let edited = f.read().unwrap().replace("\"npx\"", "\"node\"");
    f.write(&edited);
    assert_eq!(f.undo(&id), Err(ActivationError::Conflict));
    let draft = f.draft("empty");
    assert_eq!(draft.view.mcp[0].action, "released");
    assert!(draft.view.mcp[0].changed_outside);
    f.apply("empty");
    assert_eq!(f.read().unwrap(), edited);
}

#[test]
fn a_locked_keyring_or_unsafe_file_blocks_without_writes() {
    let f = Fixture::new();
    f.library(Some(ORIGINAL));
    let draft = f.draft("a");
    f.vault.locked.store(true, Ordering::Relaxed);
    let result =
        draft
            .plan
            .unwrap()
            .apply(&ProfileStore::new(f.seiri()), &f.seiri(), &f.claude(), true);
    assert_eq!(result.err(), Some(ActivationError::Keyring));
    assert_eq!(f.read().unwrap(), ORIGINAL);
    f.vault.locked.store(false, Ordering::Relaxed);
    for bad in ["[]", "{\"mcpServers\": []}", "{\"a\": 1, \"a\": 2}"] {
        f.write(bad);
        let draft = f.draft("a");
        assert!(draft.plan.is_none());
        assert_eq!(draft.view.blockers, [ActivationError::McpFile.to_string()]);
        assert_eq!(f.read().unwrap(), bad);
    }
    f.write(ORIGINAL);
    f.profile("ghost", "mcp=['ghost']");
    assert_eq!(
        f.draft("ghost").view.blockers,
        [ActivationError::McpUnavailable.to_string()]
    );
}

#[test]
fn a_lost_key_offers_a_release_that_keeps_the_file_and_the_managed_files() {
    let f = Fixture::new();
    f.library(Some(ORIGINAL));
    f.profile("mixed", "commands=['check']\nmcp=['alpha']");
    let command = f.seiri().join("library/commands/check.md");
    fs::create_dir_all(command.parent().unwrap()).unwrap();
    fs::write(&command, "check\n").unwrap();
    f.apply("mixed");
    let written = f.read().unwrap();
    let release = |acknowledged| {
        activation_apply::release_mcp_with_vault(
            &f.seiri(),
            &f.claude(),
            acknowledged,
            f.vault.clone(),
        )
    };
    assert_eq!(
        release(true),
        Err(ActivationError::Conflict),
        "key still works"
    );
    *f.vault.key.lock().unwrap() = None;

    let draft = f.draft("empty");
    assert!(draft.plan.is_none());
    assert_eq!(draft.view.blockers, [ActivationError::Keyring.to_string()]);
    assert!(draft.view.mcp_release);
    assert!(f.vault.key.lock().unwrap().is_none(), "no second key");

    assert_eq!(release(false), Err(ActivationError::Acknowledge));
    release(true).unwrap();
    assert_eq!(f.read().unwrap(), written);
    assert_eq!(
        fs::read(f.claude().join("commands/check.md")).unwrap(),
        b"check\n"
    );

    let draft = f.draft("empty");
    assert!(draft.view.blockers.is_empty(), "{:?}", draft.view.blockers);
    assert!(!draft.view.mcp_release);
    let released = draft.view.undo_transaction.clone().unwrap();
    assert_eq!(
        f.undo(&released),
        Err(ActivationError::Unavailable),
        "release is final"
    );
    assert!(draft.view.mcp.is_empty());
    f.apply("empty");
    assert!(!f.claude().join("commands/check.md").exists());
    assert_eq!(f.read().unwrap(), written);
    assert!(server(&written, "alpha").is_some());

    f.apply("b");
    assert!(
        f.vault.key.lock().unwrap().is_some(),
        "new key after release"
    );
}
