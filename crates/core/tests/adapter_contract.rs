use seiri_core::{
    activation::Status,
    adapters::{Adapter, ClaudeCodeAdapter, RootStatus},
    profile_store::ProfileStore,
    profiles::AgentId,
};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(windows)]
const BINARY: &str = "claude.exe";
#[cfg(not(windows))]
const BINARY: &str = "claude";

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-adapter-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("seiri")).unwrap();
        fs::create_dir_all(path.join("claude")).unwrap();
        Self(path)
    }
    fn file(&self, relative: &str, bytes: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn profile(&self, name: &str, fields: &str) {
        self.file(
            &format!("seiri/profiles/{name}.toml"),
            &format!("name='{name}'\nscope='global'\ntargets=['claude']\n{fields}"),
        );
    }
    fn adapter(&self) -> ClaudeCodeAdapter {
        ClaudeCodeAdapter::new(self.0.join("seiri"), self.0.join("claude")).unwrap()
    }
    fn store(&self) -> ProfileStore {
        ProfileStore::new(self.0.join("seiri"))
    }
    fn search_path(&self, folders: &[&Path]) -> OsString {
        std::env::join_paths(folders).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-adapter-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn rejects_relative_roots() {
    assert!(ClaudeCodeAdapter::new("seiri", std::env::temp_dir()).is_err());
    assert!(ClaudeCodeAdapter::new(std::env::temp_dir(), ".claude").is_err());
}

#[test]
fn detect_finds_the_binary_in_absolute_search_folders_only() {
    let f = Fixture::new();
    f.file(&format!("bin/{BINARY}"), "");
    f.file(&format!("other/{BINARY}"), "");
    let adapter = f.adapter();
    let found = adapter.detect(Some(&f.search_path(&[
        &f.0.join("empty"),
        &f.0.join("bin"),
        &f.0.join("other"),
    ])));
    assert_eq!(found.agent, AgentId::Claude);
    assert_eq!(found.binary, Some(f.0.join("bin").join(BINARY)));
    assert_eq!(found.config_root, RootStatus::Present);

    // A relative entry would resolve against the working folder; it is skipped.
    let relative = adapter.detect(Some(&f.search_path(&[Path::new("bin")])));
    assert_eq!(relative.binary, None);
    assert_eq!(adapter.detect(None).binary, None);

    // A folder with the binary name is not a binary.
    fs::create_dir_all(f.0.join("dir").join(BINARY)).unwrap();
    assert_eq!(
        adapter
            .detect(Some(&f.search_path(&[&f.0.join("dir")])))
            .binary,
        None
    );
}

#[test]
fn detect_reports_a_missing_config_root() {
    let f = Fixture::new();
    let adapter = ClaudeCodeAdapter::new(f.0.join("seiri"), f.0.join("missing")).unwrap();
    assert_eq!(adapter.detect(None).config_root, RootStatus::Missing);
    assert_eq!(adapter.read().root_status, RootStatus::Missing);
}

#[test]
fn detect_and_read_agree_on_a_rejected_root() {
    let f = Fixture::new();
    f.file("file-root", "");
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut roots = vec![f.0.join("file-root")];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(f.0.join("claude"), f.0.join("link-root")).unwrap();
        roots.push(f.0.join("link-root"));
    }
    for root in roots {
        let adapter = ClaudeCodeAdapter::new(f.0.join("seiri"), root).unwrap();
        assert_eq!(adapter.detect(None).config_root, RootStatus::Rejected);
        assert_eq!(adapter.read().root_status, RootStatus::Rejected);
    }
}

#[test]
fn plan_drops_the_prepared_activation_when_a_comparison_is_blocked() {
    let f = Fixture::new();
    f.profile("broken", "commands=['missing']");
    let plan = f.adapter().plan(&f.store(), "broken").unwrap();
    assert!(plan
        .comparison
        .rows
        .iter()
        .any(|row| row.status == Status::Blocked));
    assert!(plan.draft.plan.is_none());
    assert!(!plan.draft.view.blockers.is_empty());
}

#[test]
fn apply_and_revert_round_trip_through_the_contract() {
    let f = Fixture::new();
    f.profile("a", "commands=['alpha']");
    f.file("seiri/library/commands/alpha.md", "alpha\n");
    f.file("claude/commands/alpha.md", "foreign\r\n");
    let adapter = f.adapter();
    let plan = adapter.plan(&f.store(), "a").unwrap();
    let prepared = plan.draft.plan.expect("plan is ready");
    let record = adapter.apply(&f.store(), prepared, true).unwrap();
    assert_eq!(
        fs::read(f.0.join("claude/commands/alpha.md")).unwrap(),
        b"alpha\n"
    );
    assert!(adapter
        .read()
        .items
        .iter()
        .any(|item| item.relative_path.ends_with("alpha.md")));
    adapter.revert(&record.id, true).unwrap();
    assert_eq!(
        fs::read(f.0.join("claude/commands/alpha.md")).unwrap(),
        b"foreign\r\n"
    );
    adapter.recover(true).unwrap();
}
