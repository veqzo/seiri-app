//! Synthetic library documents and an injected secret store only.
use seiri_core::{
    codex_toml::{ServerSpec, ServerTransport},
    mcp::{
        CodexResolveError, McpError, McpLibrary, SecretCleanupError, SecretReadError, SecretReader,
        SecretStore, SecretWriteError,
    },
};
use serde_json::{json, Value};
use std::{
    cell::Cell,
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
            "seiri-mcp-codex-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("home")).unwrap();
        Self(root)
    }
    fn import(&self, servers: Value) -> Store {
        fs::write(
            self.0.join("home/.claude.json"),
            serde_json::to_vec(&json!({ "mcpServers": servers })).unwrap(),
        )
        .unwrap();
        let mut store = Store::default();
        McpLibrary::new(self.0.join("seiri"))
            .import_claude(&self.0.join("home"), &mut store)
            .unwrap();
        store
    }
    fn mcp(&self) -> McpLibrary {
        McpLibrary::new(self.0.join("seiri"))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seiri-mcp-codex-"));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
struct Store {
    entries: BTreeMap<String, Vec<u8>>,
    reads: Cell<usize>,
}
impl SecretStore for Store {
    fn put_new(&mut self, id: &str, bytes: &[u8]) -> Result<(), SecretWriteError> {
        self.entries.insert(id.into(), bytes.to_vec());
        Ok(())
    }
    fn delete(&mut self, id: &str) -> Result<(), SecretCleanupError> {
        self.entries.remove(id);
        Ok(())
    }
}
impl SecretReader for Store {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        self.reads.set(self.reads.get() + 1);
        self.entries
            .get(id)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(SecretReadError)
    }
}

fn strings(values: &[zeroize::Zeroizing<String>]) -> Vec<&str> {
    values.iter().map(|v| v.as_str()).collect()
}

#[test]
fn maps_stdio_and_http_to_the_neutral_description() {
    let f = Fixture::new();
    let store = f.import(json!({
        "local": {"command": "npx", "args": ["--key=FAKE_ARG", "C:\\fixture\\path"], "env": {"B": "FAKE_B", "A": "FAKE_A"}},
        "bare": {"command": "run"},
        "remote": {"type": "streamable-http", "url": "https://example.invalid/mcp", "headers": {"Authorization": "Bearer FAKE"}}
    }));
    let ServerSpec { name, transport } = f.mcp().resolve_codex("local", &store).unwrap();
    assert_eq!(name, "local");
    let ServerTransport::Stdio { command, args, env } = transport else {
        panic!("stdio expected")
    };
    assert_eq!(command.as_str(), "npx");
    assert_eq!(strings(&args), ["--key=FAKE_ARG", "C:\\fixture\\path"]);
    let env: Vec<_> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(env.len(), 2);
    assert!(env.contains(&("A", "FAKE_A")) && env.contains(&("B", "FAKE_B")));
    let ServerTransport::Stdio { args, env, .. } =
        f.mcp().resolve_codex("bare", &store).unwrap().transport
    else {
        panic!("stdio expected")
    };
    assert!(args.is_empty() && env.is_empty());
    let ServerTransport::Http { url, headers } =
        f.mcp().resolve_codex("remote", &store).unwrap().transport
    else {
        panic!("http expected")
    };
    assert_eq!(url.as_str(), "https://example.invalid/mcp");
    assert_eq!(headers[0].0.as_str(), "Authorization");
    assert_eq!(headers[0].1.as_str(), "Bearer FAKE");
}

#[test]
fn sse_extra_and_odd_names_block_before_any_secret_is_read() {
    let f = Fixture::new();
    let store = f.import(json!({
        "legacy": {"type": "sse", "url": "https://example.invalid/events"},
        "extra": {"command": "x", "description": "FAKE_EXTRA"},
        "dotted.name": {"command": "x"}
    }));
    for (name, expected) in [
        ("legacy", CodexResolveError::Sse),
        ("extra", CodexResolveError::Extra),
    ] {
        assert_eq!(
            f.mcp().resolve_codex(name, &store).err(),
            Some(expected),
            "{name}"
        );
    }
    assert_eq!(
        f.mcp().resolve_codex("dotted.name", &store).err(),
        Some(CodexResolveError::Name)
    );
    assert_eq!(store.reads.get(), 0);
    assert!(matches!(
        f.mcp().resolve_codex("missing", &store),
        Err(CodexResolveError::Mcp(
            McpError::Unavailable | McpError::Invalid
        ))
    ));
    assert!(matches!(
        f.mcp().resolve_codex("../x", &store),
        Err(CodexResolveError::Mcp(McpError::Invalid))
    ));
}

#[test]
fn profile_validates_every_server_before_reading_secrets() {
    let f = Fixture::new();
    let store = f.import(json!({
        "valid": {"command": "npx"},
        "legacy": {"type": "sse", "url": "https://example.invalid/events"}
    }));
    assert!(matches!(
        f.mcp()
            .resolve_codex_profile(&["valid".into(), "legacy".into()], &store),
        Err(CodexResolveError::Sse)
    ));
    assert_eq!(store.reads.get(), 0);
    let result = f
        .mcp()
        .resolve_codex_profile(&["valid".into()], &store)
        .unwrap();
    assert_eq!(result[0].name, "valid");
    assert!(store.reads.get() > 0);
}

#[test]
fn oversized_values_are_a_limit_error() {
    let f = Fixture::new();
    let mut store = f.import(json!({"local": {"command": "npx"}}));
    for (id, value) in store.entries.iter_mut() {
        if id.ends_with("-command") {
            *value = format!("\"{}\"", "a".repeat(2100)).into_bytes();
        }
    }
    assert_eq!(
        f.mcp().resolve_codex("local", &store).err(),
        Some(CodexResolveError::Mcp(McpError::Limit))
    );
}
