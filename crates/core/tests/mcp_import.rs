//! Synthetic MCP configurations and an injected secret store only.
//! These tests never use the native keyring or an actual user home.
use seiri_core::{
    library::{Kind, LibraryStore},
    mcp::{
        McpError, McpLibrary, SecretCleanupError, SecretReadError, SecretReader, SecretStore,
        SecretWriteError, MAX_SECRET_BYTES,
    },
    profile_store::{ProfileStore, StoreError},
    profiles::ProfileReferences,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use zeroize::Zeroizing;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-mcp-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("home")).unwrap();
        Self(root)
    }
    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
    fn local(&self) -> PathBuf {
        self.0.join("seiri")
    }
    fn mcp(&self) -> McpLibrary {
        McpLibrary::new(self.local())
    }
    fn source(&self, value: Value) {
        self.raw(&serde_json::to_vec(&value).unwrap());
    }
    fn raw(&self, bytes: &[u8]) {
        fs::write(self.home().join(".claude.json"), bytes).unwrap();
    }
    fn destination(&self, name: &str) -> PathBuf {
        self.local().join(format!("library/mcp/{name}.json"))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            self.0.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(self
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-mcp-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
struct FakeStore {
    entries: BTreeMap<String, Vec<u8>>,
    writes: usize,
    deletes: usize,
    fail_on: Option<usize>,
    phase: Option<SecretWriteError>,
    cleanup_fails: bool,
    publish_collision: Option<PathBuf>,
}
impl SecretStore for FakeStore {
    fn put_new(&mut self, id: &str, bytes: &[u8]) -> Result<(), SecretWriteError> {
        self.writes += 1;
        if self.fail_on == Some(self.writes) {
            let phase = self.phase.unwrap_or(SecretWriteError::BeforeWrite);
            if phase == SecretWriteError::MayHaveWritten {
                self.entries.insert(id.into(), bytes.to_vec());
            }
            return Err(phase);
        }
        assert!(!self.entries.contains_key(id));
        self.entries.insert(id.into(), bytes.to_vec());
        if let Some(path) = self.publish_collision.take() {
            fs::write(path, "concurrent writer fixture").unwrap();
        }
        Ok(())
    }
    fn delete(&mut self, id: &str) -> Result<(), SecretCleanupError> {
        self.deletes += 1;
        if self.cleanup_fails {
            return Err(SecretCleanupError);
        }
        self.entries.remove(id);
        Ok(())
    }
}

impl SecretReader for FakeStore {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        self.entries
            .get(id)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(SecretReadError)
    }
}

#[test]
fn resolves_maximum_source_field_count_with_an_added_canonical_type() {
    let f = Fixture::new();
    let mut server = serde_json::Map::new();
    server.insert("command".into(), json!("fixture"));
    for index in 0..127 {
        server.insert(format!("x{index}"), json!(0));
    }
    f.source(json!({"mcpServers": {"boundary": server.clone()}}));
    let mut store = FakeStore::default();
    assert_eq!(
        f.mcp()
            .import_claude(&f.home(), &mut store)
            .unwrap()
            .imported,
        1
    );
    server.insert("type".into(), json!("stdio"));
    let resolved = f.mcp().resolve_claude("boundary", &store).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&resolved).unwrap(),
        Value::Object(server)
    );
}

#[test]
fn resolves_all_transports_and_unknown_options_without_writing_files() {
    let f = Fixture::new();
    let original = payloads();
    f.source(original.clone());
    let source = fs::read(f.home().join(".claude.json")).unwrap();
    let mut store = FakeStore::default();
    assert_eq!(
        f.mcp()
            .import_claude(&f.home(), &mut store)
            .unwrap()
            .imported,
        3
    );
    for (name, kind) in [("local", "stdio"), ("remote", "http"), ("legacy", "sse")] {
        let library = fs::read(f.destination(name)).unwrap();
        let output = f.mcp().resolve_claude(name, &store).unwrap();
        let actual: Value = serde_json::from_slice(&output).unwrap();
        let mut expected = original["mcpServers"][name].clone();
        expected["type"] = json!(kind);
        assert_eq!(actual, expected);
        assert_eq!(fs::read(f.destination(name)).unwrap(), library);
    }
    assert_eq!(fs::read(f.home().join(".claude.json")).unwrap(), source);
    assert_eq!(store.writes, 7);
    assert_eq!(store.deletes, 0);
}

#[test]
fn validates_all_references_before_any_secret_read() {
    struct NeverRead;
    impl SecretReader for NeverRead {
        fn read(&self, _: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
            panic!("invalid documents must fail before keyring access")
        }
    }
    let f = Fixture::new();
    f.source(payloads());
    f.mcp()
        .import_claude(&f.home(), &mut FakeStore::default())
        .unwrap();
    let original: Value =
        serde_json::from_slice(&fs::read(f.destination("local")).unwrap()).unwrap();
    for reference in [
        "vendor/login",
        "seiri/other/mcp-00000000000000000000000000000000-extra",
        "seiri/local/mcp-00000000000000000000000000000000-command",
    ] {
        let mut document = original.clone();
        document["extra"]["claude"]["$secret"] = json!(reference);
        fs::write(
            f.destination("local"),
            serde_json::to_vec(&document).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            f.mcp().resolve_claude("local", &NeverRead),
            Err(McpError::Invalid)
        ));
    }
}

#[test]
fn missing_corrupt_and_oversized_records_return_sanitized_errors() {
    let f = Fixture::new();
    f.source(payloads());
    let mut store = FakeStore::default();
    f.mcp().import_claude(&f.home(), &mut store).unwrap();
    let command = store
        .entries
        .keys()
        .find(|id| id.ends_with("-command"))
        .unwrap()
        .clone();
    for bytes in [
        None,
        Some(b"FAKE_CORRUPT_SECRET".to_vec()),
        Some(b"123".to_vec()),
        Some(b"\" \"".to_vec()),
        Some(vec![b'x'; MAX_SECRET_BYTES + 1]),
    ] {
        store.entries.remove(&command);
        if let Some(bytes) = bytes {
            store.entries.insert(command.clone(), bytes);
        }
        let error = f.mcp().resolve_claude("local", &store).err().unwrap();
        assert!(!error.to_string().contains("FAKE"));
        assert!(!error.to_string().contains(&command));
    }
}

#[test]
fn extra_cannot_override_transport_fields_and_corrupt_nested_fields_are_rejected() {
    let f = Fixture::new();
    f.source(payloads());
    let mut store = FakeStore::default();
    f.mcp().import_claude(&f.home(), &mut store).unwrap();
    let original = store.entries.clone();
    for (suffix, corrupt) in [
        ("extra", r#"{"type":"http"}"#),
        ("extra", r#"{"command":"override"}"#),
        ("extra", r#"{"custom":1,"custom":2}"#),
        ("args", r#"[12]"#),
        ("env", r#"{"TOKEN":"one","TOKEN":"two"}"#),
        ("env", r#"{"TOKEN":12}"#),
    ] {
        store.entries = original.clone();
        let id = store
            .entries
            .keys()
            .find(|id| id.ends_with(&format!("-{suffix}")))
            .unwrap()
            .clone();
        store.entries.insert(id, corrupt.as_bytes().to_vec());
        assert!(matches!(
            f.mcp().resolve_claude("local", &store),
            Err(McpError::Invalid)
        ));
    }
    store.entries = original;
    let id = store
        .entries
        .keys()
        .find(|id| id.ends_with("-url"))
        .unwrap()
        .clone();
    let name = if id.contains("/remote/") {
        "remote"
    } else {
        "legacy"
    };
    store.entries.insert(id, br#""file:///fixture""#.to_vec());
    assert!(matches!(
        f.mcp().resolve_claude(name, &store),
        Err(McpError::Invalid)
    ));
}

fn payloads() -> Value {
    json!({
        "oauthAccount": {"neverImport": "FAKE_VENDOR_LOGIN_SENTINEL"},
        "projects": {"ignored": {"mcpServers": {"not-global": {"command": "ignored"}}}},
        "mcpServers": {
            "local": {"command": "npx", "args": ["--api-key=FAKE_ARG_SECRET", "C:\\fixture\\path"], "env": {"API_KEY": "FAKE_ENV_SECRET"}, "description": "FAKE_DESCRIPTION_SECRET", "custom": {"nested": "FAKE_EXTRA_SECRET"}},
            "remote": {"type": "streamable-http", "url": "https://example.invalid/mcp?key=FAKE_URL_SECRET", "headers": {"Authorization": "Bearer FAKE_HEADER_SECRET"}},
            "legacy": {"type": "sse", "url": "https://example.invalid/events"}
        }
    })
}

#[test]
fn protects_all_payload_fields_and_ignores_unrelated_vendor_data() {
    let f = Fixture::new();
    f.source(payloads());
    let original = fs::read(f.home().join(".claude.json")).unwrap();
    let mut store = FakeStore::default();
    let report = f.mcp().import_claude(&f.home(), &mut store).unwrap();
    assert_eq!((report.imported, report.rejected, report.failed), (3, 0, 0));
    assert_eq!(store.entries.len(), 7); // local4 + remote2 + sse1
    let combined: String = ["local", "remote", "legacy"]
        .iter()
        .map(|name| fs::read_to_string(f.destination(name)).unwrap())
        .collect();
    for marker in [
        "FAKE_ARG_SECRET",
        "FAKE_ENV_SECRET",
        "FAKE_DESCRIPTION_SECRET",
        "FAKE_EXTRA_SECRET",
        "FAKE_URL_SECRET",
        "FAKE_HEADER_SECRET",
        "FAKE_VENDOR_LOGIN_SENTINEL",
        "npx",
        "example.invalid",
    ] {
        assert!(!combined.contains(marker));
    }
    assert!(!store
        .entries
        .values()
        .any(|bytes| String::from_utf8_lossy(bytes).contains("FAKE_VENDOR_LOGIN_SENTINEL")));
    let local: Value = serde_json::from_slice(&fs::read(f.destination("local")).unwrap()).unwrap();
    for field in ["command", "args", "env"] {
        assert!(local[field]["$secret"].is_string());
    }
    let args_id = local["args"]["$secret"].as_str().unwrap();
    let args: Value = serde_json::from_slice(&store.entries[args_id]).unwrap();
    assert_eq!(args, payloads()["mcpServers"]["local"]["args"]);
    let extra: Value = serde_json::from_slice(
        &store.entries[local["extra"]["claude"]["$secret"].as_str().unwrap()],
    )
    .unwrap();
    assert_eq!(extra["custom"], payloads()["mcpServers"]["local"]["custom"]);
    assert_eq!(extra["description"], "FAKE_DESCRIPTION_SECRET");
    assert_eq!(
        f.mcp().summary("remote").unwrap().transport.as_str(),
        "http"
    );
    let preview = LibraryStore::new(f.local())
        .preview(Kind::Mcp, "local")
        .unwrap();
    assert!(preview.contains("Transport: stdio"));
    assert!(!preview.contains("FAKE_") && !preview.contains("$secret") && !preview.contains("npx"));
    assert_eq!(LibraryStore::new(f.local()).list().unwrap().items.len(), 3);
    assert_eq!(fs::read(f.home().join(".claude.json")).unwrap(), original);
}

#[test]
fn existing_destinations_skip_keyring_access_and_are_never_overwritten() {
    let f = Fixture::new();
    f.source(json!({"mcpServers": {"local": {"command": "first"}}}));
    let mut store = FakeStore::default();
    f.mcp().import_claude(&f.home(), &mut store).unwrap();
    let before = fs::read(f.destination("local")).unwrap();
    let entries = store.entries.clone();
    f.source(json!({"mcpServers": {"local": {"command": "changed"}}}));
    let report = f.mcp().import_claude(&f.home(), &mut store).unwrap();
    assert_eq!((report.imported, report.conflicts), (0, 1));
    assert_eq!(store.writes, 1);
    assert_eq!(store.entries, entries);
    assert_eq!(fs::read(f.destination("local")).unwrap(), before);
}

#[test]
fn keyring_errors_roll_back_only_owned_entries_including_partial_writes() {
    for phase in [
        SecretWriteError::BeforeWrite,
        SecretWriteError::MayHaveWritten,
        SecretWriteError::Exists,
    ] {
        let f = Fixture::new();
        f.source(json!({"mcpServers": {"local": {"command": "binary", "args": ["FAKE_SECRET"]}}}));
        let mut store = FakeStore {
            fail_on: Some(2),
            phase: Some(phase),
            ..Default::default()
        };
        let report = f.mcp().import_claude(&f.home(), &mut store).unwrap();
        assert_eq!(
            (report.imported, report.failed, report.cleanup_failed),
            (0, 1, 0)
        );
        assert!(!f.destination("local").exists());
        assert!(store.entries.is_empty());
        assert_eq!(
            store.deletes,
            if phase == SecretWriteError::MayHaveWritten {
                2
            } else {
                1
            }
        );
    }
}

#[test]
fn cleanup_failure_is_visible_and_never_publishes_plaintext_or_a_broken_entry() {
    let f = Fixture::new();
    f.source(json!({"mcpServers": {"local": {"command": "FAKE_SECRET", "args": []}}}));
    let mut store = FakeStore {
        fail_on: Some(2),
        phase: Some(SecretWriteError::BeforeWrite),
        cleanup_fails: true,
        ..Default::default()
    };
    let report = f.mcp().import_claude(&f.home(), &mut store).unwrap();
    assert_eq!((report.failed, report.cleanup_failed), (1, 1));
    assert!(!f.destination("local").exists());
    assert_eq!(store.entries.len(), 1);
    assert!(!serde_json::to_string(&report)
        .unwrap()
        .contains("FAKE_SECRET"));
}

#[test]
fn publication_failure_keeps_the_existing_file_and_rolls_back_new_keyring_entries() {
    let f = Fixture::new();
    f.source(json!({"mcpServers": {"local": {"command": "FAKE_SECRET"}}}));
    let mut store = FakeStore {
        publish_collision: Some(f.destination("local")),
        ..Default::default()
    };
    let report = f.mcp().import_claude(&f.home(), &mut store).unwrap();
    assert_eq!((report.failed, report.imported), (1, 0));
    assert!(store.entries.is_empty());
    assert_eq!(
        fs::read_to_string(f.destination("local")).unwrap(),
        "concurrent writer fixture"
    );
}

#[test]
fn malformed_maps_duplicates_null_and_nonportable_names_do_not_access_the_keyring() {
    let f = Fixture::new();
    let mut store = FakeStore::default();
    for raw in [
        r#"{"mcpServers":null}"#,
        r#"{"mcpServers":{"x":{"command":"one"},"x":{"command":"two"}}}"#,
        r#"{"mcpServers":{},"mcpServers":{}}"#,
        r#"{"mcpServers":[]}"#,
    ] {
        f.raw(raw.as_bytes());
        assert!(f.mcp().import_claude(&f.home(), &mut store).is_err());
    }
    for (name, server) in [
        ("../escape", json!({"command":"x"})),
        ("con", json!({"command":"x"})),
        ("auth", json!({"command":"x"})),
        (
            "wrong",
            json!({"command":"x","url":"https://example.invalid"}),
        ),
        (
            "wrong",
            json!({"type":"http","url":"https://example.invalid","env":{}}),
        ),
        ("wrong", json!({"type":"http","url":"file:///fake"})),
        ("wrong", json!({"command":" "})),
        ("wrong", json!({"command":"x","env":{"A":42}})),
        ("wrong", json!({"command":"x","args":[42]})),
    ] {
        f.source(json!({"mcpServers": {name: server}}));
        let report = f.mcp().import_claude(&f.home(), &mut store).unwrap();
        assert_eq!(report.rejected, 1);
    }
    f.raw(br#"{"mcpServers":{"x":{"command":"one","command":"two"}}}"#);
    assert_eq!(
        f.mcp()
            .import_claude(&f.home(), &mut store)
            .unwrap()
            .rejected,
        1
    );
    assert_eq!(store.writes, 0);
}

#[test]
fn source_and_per_payload_limits_fail_before_any_keyring_write() {
    let f = Fixture::new();
    let mut store = FakeStore::default();
    f.raw(&vec![b'x'; 1024 * 1024 + 1]);
    assert_eq!(
        f.mcp().import_claude(&f.home(), &mut store).err(),
        Some(McpError::Limit)
    );
    for server in [
        json!({"command": "x", "env": {"KEY": "x".repeat(MAX_SECRET_BYTES)}}),
        json!({"command":"x", "unknown":{"private":"x".repeat(MAX_SECRET_BYTES)}}),
    ] {
        f.source(json!({"mcpServers":{"large":server}}));
        assert_eq!(
            f.mcp()
                .import_claude(&f.home(), &mut store)
                .unwrap()
                .rejected,
            1
        );
    }
    assert_eq!(store.writes, 0);
    assert!(!f.local().exists());
    let too_many: serde_json::Map<String, Value> = (0..129)
        .map(|index| (format!("server-{index}"), json!({"command":"fixture"})))
        .collect();
    f.source(json!({"mcpServers": too_many}));
    assert!(f.mcp().import_claude(&f.home(), &mut store).is_err());
    assert_eq!(store.writes, 0);
}

#[cfg(windows)]
#[test]
fn fixed_config_reader_rejects_a_junction_in_the_home_path() {
    use std::os::windows::process::CommandExt;
    let f = Fixture::new();
    f.source(json!({"mcpServers":{"local":{"command":"fixture"}}}));
    let alias = f.0.join("home-alias");
    let output = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&alias)
        .arg(f.home())
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(output.status.success());
    let mut store = FakeStore::default();
    assert!(f.mcp().import_claude(&alias, &mut store).is_err());
    assert_eq!(store.writes, 0);
    assert!(!f.local().exists());
}

#[cfg(unix)]
#[test]
fn fixed_config_reader_rejects_symlinked_file_and_home_path() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let sentinel = f.0.join("synthetic-source");
    fs::write(
        &sentinel,
        br#"{"mcpServers":{"local":{"command":"fixture"}}}"#,
    )
    .unwrap();
    symlink(&sentinel, f.home().join(".claude.json")).unwrap();
    let mut store = FakeStore::default();
    assert!(f.mcp().import_claude(&f.home(), &mut store).is_err());
    fs::remove_file(f.home().join(".claude.json")).unwrap();
    f.source(json!({"mcpServers":{"local":{"command":"fixture"}}}));
    let alias = f.0.join("home-alias");
    symlink(f.home(), &alias).unwrap();
    assert!(f.mcp().import_claude(&alias, &mut store).is_err());
    assert_eq!(store.writes, 0);
    assert!(!f.local().exists());
}

#[test]
fn source_missing_and_empty_do_not_probe_credentials_or_create_local_files() {
    let f = Fixture::new();
    let mut store = FakeStore::default();
    fs::write(f.home().join(".credentials.json"), b"synthetic sentinel").unwrap();
    fs::write(f.home().join(".env"), b"synthetic sentinel").unwrap();
    assert!(
        f.mcp()
            .import_claude(&f.home(), &mut store)
            .unwrap()
            .source_missing
    );
    for source in [json!({}), json!({"mcpServers": {}})] {
        f.source(source);
        let report = f.mcp().import_claude(&f.home(), &mut store).unwrap();
        assert!(!report.source_missing);
        assert_eq!(report.imported, 0);
    }
    assert_eq!(store.writes, 0);
    assert!(!f.local().exists());
}

#[test]
fn inline_payloads_and_foreign_references_are_not_exposed_by_library_preview() {
    let f = Fixture::new();
    fs::create_dir_all(f.local().join("library/mcp")).unwrap();
    for value in [
        json!({"name":"local", "transport":"stdio", "command":"FAKE_INLINE_SECRET"}),
        json!({"name":"local", "transport":"stdio", "command":{"$secret":"seiri/other/mcp-00000000000000000000000000000000-command"}}),
    ] {
        fs::write(f.destination("local"), serde_json::to_vec(&value).unwrap()).unwrap();
        let error = f.mcp().preview("local").unwrap_err().to_string();
        assert!(!error.contains("FAKE_") && !error.contains("other"));
        let listing = LibraryStore::new(f.local()).list().unwrap();
        assert_eq!(listing.rejected, 1);
        assert!(listing.items.is_empty());
    }
}

#[test]
fn mcp_profile_selection_is_persistent_backed_up_and_keeps_settings_and_tool_allowlists() {
    let f = Fixture::new();
    f.source(json!({"mcpServers":{"local":{"command":"binary"}}}));
    let mut store = FakeStore::default();
    f.mcp().import_claude(&f.home(), &mut store).unwrap();
    let profiles = ProfileStore::new(f.local());
    profiles.create("backend").unwrap();
    let source = "name='backend'\nscope='global'\ntargets=['claude']\nmcp=[\n # retained MCP comment\n 'missing',\n]\n[settings.claude]\nforeign={value=42}\n[mcp_tools]\nmissing=['keep']\n";
    fs::write(f.local().join("profiles/backend.toml"), source).unwrap();
    let expected = profiles.load("backend").unwrap().summary().references();
    let selected = ProfileReferences {
        mcp: vec!["missing".into(), "local".into()],
        ..expected.clone()
    };
    profiles
        .save_references("backend", &expected, &selected)
        .unwrap();
    let saved = profiles.load("backend").unwrap();
    assert_eq!(saved.summary().mcp, ["missing", "local"]);
    assert!(saved.to_toml().contains("# retained MCP comment"));
    assert!(saved.to_toml().contains("foreign={value=42}"));
    assert!(saved.to_toml().contains("missing=['keep']"));
    assert_eq!(
        profiles.save_references("backend", &expected, &selected),
        Err(StoreError::Conflict)
    );
    let backup = fs::read_dir(f.local().join("backups"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("profiles/backend.toml");
    assert_eq!(fs::read(backup).unwrap(), source.as_bytes());
    assert_eq!(store.writes, 1);
}

#[test]
fn hard_linked_source_and_relative_home_are_rejected_before_parsing() {
    let f = Fixture::new();
    let mut store = FakeStore::default();
    fs::write(f.0.join("sentinel"), b"synthetic source").unwrap();
    fs::hard_link(f.0.join("sentinel"), f.home().join(".claude.json")).unwrap();
    assert_eq!(
        f.mcp().import_claude(&f.home(), &mut store).err(),
        Some(McpError::Invalid)
    );
    assert_eq!(
        f.mcp()
            .import_claude(std::path::Path::new("relative"), &mut store)
            .err(),
        Some(McpError::Invalid)
    );
    assert_eq!(store.writes, 0);
}

#[test]
#[ignore = "Opt-in native test: creates and removes a synthetic Seiri-owned keyring entry"]
fn native_keyring_persists_synthetic_data_and_cleans_up_its_owned_entry() {
    use seiri_core::mcp::NativeSecretStore;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let nonce: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let id = format!("seiri/native-smoke/mcp-{nonce}-command");
    let mut native = NativeSecretStore;
    match native.put_new(&id, br#""synthetic Seiri keyring fixture""#) {
        Ok(()) => (),
        Err(SecretWriteError::MayHaveWritten) => {
            let _ = native.delete(&id);
            panic!("Native keyring write failed");
        }
        Err(error) => panic!("Native keyring is unavailable: {error:?}"),
    }
    struct Cleanup(String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = NativeSecretStore.delete(&self.0);
        }
    }
    let _cleanup = Cleanup(id.clone());
    let mut reopened = NativeSecretStore;
    assert_eq!(
        reopened.put_new(&id, b"must not overwrite"),
        Err(SecretWriteError::Exists)
    );
    reopened.delete(&id).unwrap();
    reopened.put_new(&id, b"synthetic second value").unwrap();
    reopened.delete(&id).unwrap();
}
