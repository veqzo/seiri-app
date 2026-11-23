//! Compare activated Antigravity files with independently hand-placed fixture bytes.
//! Antigravity profiles cannot contain subagents (ADR 0036), so `all-on` leaves out `agents/`.
use seiri_core::{
    activation_apply::{prepare_antigravity_with_vault, SkillMode},
    backup_crypto::{BackupKeyError, BackupKeys},
    file_transactions::AntigravityRoots,
    mcp::{SecretCleanupError, SecretReadError, SecretReader, SecretStore, SecretWriteError},
    profile_store::ProfileStore,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use zeroize::Zeroizing;

#[derive(Default)]
struct Vault {
    key: Mutex<Option<[u8; 32]>>,
    secrets: Mutex<BTreeMap<String, Vec<u8>>>,
}
impl SecretReader for Vault {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        self.secrets
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(SecretReadError)
    }
}
impl SecretStore for &Vault {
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
impl BackupKeys for Vault {
    fn backup_key(&self, create: bool) -> Result<Zeroizing<[u8; 32]>, BackupKeyError> {
        let mut key = self.key.lock().unwrap();
        if create && key.is_none() {
            *key = Some([3; 32]);
        }
        key.map(Zeroizing::new).ok_or(BackupKeyError)
    }
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/"),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}
#[test]
fn activated_fixtures_equal_hand_placed_files() {
    static ID: AtomicU64 = AtomicU64::new(0);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/fixtures/token");
    for variant in ["lean", "all-on"] {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-antigravity-equivalence-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        let _guard = Temp(root.clone());
        for dir in ["seiri", "codex", "antigravity", "agents", "claude", "home"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let fixture = fixtures.join(variant);
        let instructions = fs::read(fixture.join("CLAUDE.md")).unwrap();
        write(
            &root.join("seiri/library/instructions/main.md"),
            &instructions,
        );
        let skills: &[&str] = if variant == "lean" {
            &["commit-notes"]
        } else {
            &["commit-notes", "review-checklist"]
        };
        let mut expected = BTreeMap::new();
        expected.insert("antigravity/AGENTS.md".to_owned(), instructions);
        for name in skills {
            let bytes = fs::read(fixture.join("skills").join(name).join("SKILL.md")).unwrap();
            write(
                &root
                    .join("seiri/library/skills")
                    .join(name)
                    .join("SKILL.md"),
                &bytes,
            );
            expected.insert(format!("antigravity/skills/{name}/SKILL.md"), bytes);
        }
        let names = skills
            .iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let profile = format!("name='fixture'\nscope='global'\ntargets=['antigravity']\ninstructions='main'\nskills=[{names}]\n");
        write(
            &root.join("seiri/profiles/fixture.toml"),
            profile.as_bytes(),
        );
        let store = ProfileStore::new(root.join("seiri"));
        let roots = AntigravityRoots::capture(
            &root.join("seiri"),
            &root.join("antigravity"),
            &root.join("claude"),
            &root.join("codex"),
            &root.join("agents"),
            &root.join("home"),
        )
        .unwrap();
        let draft = prepare_antigravity_with_vault(
            &store,
            roots,
            "fixture",
            SkillMode::Copy,
            Arc::new(Vault::default()),
        );
        assert!(
            draft.view.blockers.is_empty(),
            "{variant}: {:?}",
            draft.view.blockers
        );
        draft.plan.unwrap().apply(&store, true).unwrap();
        // State and backups are under seiri/, outside the agent roots being compared.
        let mut actual = BTreeMap::new();
        for dir in ["antigravity", "codex", "agents", "claude", "home"] {
            for (path, bytes) in tree(&root.join(dir)) {
                actual.insert(format!("{dir}/{path}"), bytes);
            }
        }
        assert_eq!(
            actual, expected,
            "{variant}: activated files differ from hand-placed files"
        );
    }
}
