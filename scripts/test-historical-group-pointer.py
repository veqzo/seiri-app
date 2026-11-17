"""Run a synthetic pending-pointer probe against explicit local Git revisions.

This probes Claude apply/recovery and detected release and recovery entry points.
It does not choose supported versions, cover all release entry points, or
approve a future group-pointer format. Cargo runs offline;
missing historical dependencies are reported as failures. Requires Python with
tarfile's data filter, Git, Rust and cached dependencies for each given commit.
Usage: python scripts/test-historical-group-pointer.py <commit> [<commit> ...]
"""

import argparse
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile


REPO = Path(__file__).resolve().parent.parent
TEST = r'''
use seiri_core::file_transactions::{FileChange, FileTransactions, TargetFile};
use std::{fs, time::{SystemTime, UNIX_EPOCH}};
/* RELEASE_TYPES */

#[test]
fn candidate_pointer_blocks_apply_and_recovery() {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("seiri-historical-{}-{nonce}", std::process::id()));
    // A separate fixture proves that apply and recovery can succeed in this
    // actual revision, so an unrelated setup error cannot mask a failure.
    let control_seiri = root.join("control/seiri");
    let control_claude = root.join("control/claude");
    fs::create_dir_all(&control_seiri).unwrap();
    fs::create_dir_all(control_claude.join("commands")).unwrap();
    let control = FileTransactions::open(&control_seiri, &control_claude).unwrap();
    let control_live = control_claude.join("commands/keep.md");
    fs::write(&control_live, b"original").unwrap();
    let record = control.apply(vec![FileChange {
        target: TargetFile::Command { name: "keep".into() },
        expected: Some(b"original".to_vec()),
        replacement: Some(b"changed".to_vec()),
    }]).unwrap();
    assert_eq!(fs::read(&control_live).unwrap(), b"changed");
    let control_pointer = control_seiri.join("activation-pending.json");
    fs::write(&control_pointer, format!(r#"{{"id":"{}"}}"#, record.id)).unwrap();
    assert!(control.recover().is_ok());
    assert!(!control_pointer.exists());
    assert_eq!(fs::read(&control_live).unwrap(), b"changed");
    drop(control);
    let seiri = root.join("seiri");
    let claude = root.join("claude");
    fs::create_dir_all(claude.join("commands")).unwrap();
    fs::create_dir(&seiri).unwrap();
    let store = FileTransactions::open(&seiri, &claude).unwrap();
    let path = seiri.join("activation-pending.json");
    let marker = seiri.join("backup-key-in-use");
    let live = claude.join("commands/keep.md");
    fs::write(&marker, b"1").unwrap();
    fs::write(&live, b"original").unwrap();
    /* RELEASE_CONTROL */
    /* SCOPES_CONTROL */
    for pointer in [
        &br#"{"id":"1-2-3","groupVersion":10}"#[..],
        &br#"{"id":"1-2-3","groupVersion":10,"state":"idle"}"#[..],
        &br#"{"id":"1-2-3","groupVersion":10,"state":"completed"}"#[..],
        &br#"{"id":"1-2-3","group":true}"#[..],
        &br#"{"id":"1-2-3","agent":"group"}"#[..],
        &br#"{"id":"1-2-3","group":"#[..],
        &[b'x'; 513][..],
    ] {
        fs::write(&path, pointer).unwrap();
        let change = FileChange {
            target: TargetFile::Command { name: "keep".into() },
            expected: Some(b"original".to_vec()),
            replacement: Some(b"changed".to_vec()),
        };
        assert!(store.apply(vec![change]).is_err());
        assert!(store.recover().is_err());
        /* RELEASE_CHECK */
        /* SCOPES_CHECK */
        assert_eq!(fs::read(&path).unwrap(), pointer);
        assert_eq!(fs::read(&marker).unwrap(), b"1");
        assert_eq!(fs::read(&live).unwrap(), b"original");
    }
    /* SCOPES_DROP */
    drop(store);
    fs::remove_dir_all(root).unwrap();
}
'''

RELEASE_TYPES = r'''
use seiri_core::{backup_crypto::{BackupKeyError, BackupKeys}, mcp::{SecretReadError, SecretReader}};
use std::sync::Arc;
use zeroize::Zeroizing;
struct MissingKey;
impl BackupKeys for MissingKey {
    fn backup_key(&self, _: bool) -> Result<Zeroizing<[u8; 32]>, BackupKeyError> { Err(BackupKeyError) }
}
impl SecretReader for MissingKey {
    fn read(&self, _: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> { Err(SecretReadError) }
}
'''
RELEASE_CHECK = r'''
        assert!(seiri_core::activation_apply::release_mcp_with_vault(
            &seiri, &claude, true, Arc::new(MissingKey)).is_err());
'''
RELEASE_CONTROL = r'''
    seiri_core::activation_apply::release_mcp_with_vault(
        &seiri, &claude, true, Arc::new(MissingKey)).unwrap();
    assert!(!marker.exists(), "the release control must reach key-marker removal");
    fs::write(&marker, b"1").unwrap();
'''

CODEX_CONTROL = r'''
    let codex = root.join("codex");
    fs::create_dir(&codex).unwrap();
    fs::write(codex.join("config.toml"), b"codex original").unwrap();
    let codex_store = FileTransactions::open_codex_with_keys(&seiri, &codex, Arc::new(MissingKey)).unwrap();
    assert!(codex_store.recover().is_ok());
    codex_store.release_codex_pending(true).unwrap();
'''
CODEX_CHECK = r'''
        assert!(codex_store.recover().is_err());
        assert!(codex_store.release_codex_pending(true).is_err());
        assert_eq!(fs::read(codex.join("config.toml")).unwrap(), b"codex original");
'''
PROJECT_CONTROL = r'''
    let project_id = "0123456789abcdef0123456789abcdef";
    fs::create_dir_all(seiri.join("projects").join(project_id)).unwrap();
    seiri_core::activation_apply::release_project(&seiri, &claude, project_id, true).unwrap();
'''
PROJECT_CHECK = r'''
        assert!(seiri_core::activation_apply::release_project(&seiri, &claude, project_id, true).is_err());
'''
DISPATCH_CONTROL = r'''
    seiri_core::activation_apply::recover_with_vault(&seiri, &claude, true, Arc::new(MissingKey)).unwrap();
'''
DISPATCH_CHECK = r'''
        assert!(seiri_core::activation_apply::recover_with_vault(&seiri, &claude, true, Arc::new(MissingKey)).is_err());
'''
ANTIGRAVITY_CONTROL = r'''
    let agents = root.join("agents");
    let antigravity = root.join("antigravity");
    let home = root.join("home");
    for dir in [&agents, &antigravity, &home] { fs::create_dir(dir).unwrap(); }
    fs::write(antigravity.join("mcp_config.json"), b"antigravity original").unwrap();
    let roots = seiri_core::file_transactions::AntigravityRoots::capture(
        &seiri, &antigravity, &claude, &codex, &agents, &home).unwrap();
    let antigravity_store = FileTransactions::open_antigravity_with_keys(roots, Arc::new(MissingKey)).unwrap();
    assert!(antigravity_store.recover().is_ok());
    antigravity_store.release_antigravity_pending(true).unwrap();
'''
ANTIGRAVITY_CHECK = r'''
        assert!(antigravity_store.recover().is_err());
        assert!(antigravity_store.release_antigravity_pending(true).is_err());
        assert_eq!(fs::read(antigravity.join("mcp_config.json")).unwrap(), b"antigravity original");
'''
COORDINATED_CONTROL = r'''
    seiri_core::activation_apply::release_mcp_coordinated_with_vault(
        &seiri, &claude, &codex, &agents, &antigravity, &home, true, Arc::new(MissingKey)).unwrap();
    assert!(!marker.exists(), "coordinated control must remove the marker");
    fs::write(&marker, b"1").unwrap();
'''
COORDINATED_CHECK = r'''
        assert!(seiri_core::activation_apply::release_mcp_coordinated_with_vault(
            &seiri, &claude, &codex, &agents, &antigravity, &home, true, Arc::new(MissingKey)).is_err());
'''
COORDINATED_CODEX_CONTROL = r'''
    let agents = root.join("agents");
    let home = root.join("home");
    fs::create_dir(&agents).unwrap();
    fs::create_dir(&home).unwrap();
    seiri_core::activation_apply::release_mcp_coordinated_with_vault(
        &seiri, &claude, &codex, &agents, &home, true, Arc::new(MissingKey)).unwrap();
    assert!(!marker.exists(), "coordinated control must remove the marker");
    fs::write(&marker, b"1").unwrap();
'''
COORDINATED_CODEX_CHECK = r'''
        assert!(seiri_core::activation_apply::release_mcp_coordinated_with_vault(
            &seiri, &claude, &codex, &agents, &home, true, Arc::new(MissingKey)).is_err());
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("revisions", nargs="+", help="local commits to probe")
    args = parser.parse_args()
    for revision in args.revisions:
        commit = subprocess.check_output(
            ["git", "rev-parse", "--verify", f"{revision}^{{commit}}"],
            cwd=REPO,
            text=True,
        ).strip()
        names = subprocess.check_output(
            ["git", "ls-tree", "-r", "--name-only", commit], cwd=REPO, text=True
        ).splitlines()
        if any(Path(name).name.startswith(".env") and Path(name).name != ".env.example" for name in names):
            raise SystemExit("Refusing to archive a revision containing a real .env file")
        archive = subprocess.check_output(["git", "archive", commit], cwd=REPO)
        print(f"Testing {commit}", flush=True)
        with tempfile.TemporaryDirectory(prefix="seiri-historical-source-") as temp:
            snapshot = Path(temp)
            with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
                tar.extractall(snapshot, filter="data")
            test = snapshot / "crates/core/tests/adr0035_historical_pending.rs"
            test.parent.mkdir(parents=True, exist_ok=True)
            release = snapshot / "crates/core/src/activation_apply/release.rs"
            has_release = release.is_file() and "pub fn release_mcp_with_vault(" in release.read_text(encoding="utf-8")
            print(f"Legacy Claude MCP release: {'tested' if has_release else 'not detected in expected source'}", flush=True)
            codex = snapshot / "crates/core/src/file_transactions/codex.rs"
            project = snapshot / "crates/core/src/activation_apply/project.rs"
            activation = snapshot / "crates/core/src/activation_apply.rs"
            antigravity = snapshot / "crates/core/src/file_transactions/antigravity.rs"
            has_codex = has_release and codex.is_file() and "pub fn release_codex_pending(" in codex.read_text(encoding="utf-8")
            has_project = project.is_file() and "pub fn release_project(" in project.read_text(encoding="utf-8")
            has_dispatch = has_release and activation.is_file() and "pub fn recover_with_vault(" in activation.read_text(encoding="utf-8")
            has_antigravity = has_codex and antigravity.is_file() and "pub fn release_antigravity_pending(" in antigravity.read_text(encoding="utf-8")
            release_source = release.read_text(encoding="utf-8") if has_release else ""
            coordinated_signature = release_source.split("pub fn release_mcp_coordinated_with_vault(", 1)
            coordinated_signature = coordinated_signature[1].split(") ->", 1)[0] if len(coordinated_signature) == 2 else ""
            has_coordinated = has_antigravity and "antigravity: &Path" in coordinated_signature
            has_codex_coordinated = has_codex and bool(coordinated_signature) and "antigravity: &Path" not in coordinated_signature
            for name, present in [("Codex", has_codex), ("project", has_project), ("recovery dispatch", has_dispatch), ("Antigravity", has_antigravity), ("coordinated", has_coordinated or has_codex_coordinated)]:
                print(f"{name}: {'tested' if present else 'not detected in expected source'}", flush=True)
            source = TEST.replace("/* RELEASE_TYPES */", RELEASE_TYPES if has_release else "")
            source = source.replace("/* RELEASE_CHECK */", RELEASE_CHECK if has_release else "")
            source = source.replace("/* RELEASE_CONTROL */", RELEASE_CONTROL if has_release else "")
            controls = (CODEX_CONTROL if has_codex else "") + (PROJECT_CONTROL if has_project else "") + (DISPATCH_CONTROL if has_dispatch else "") + (ANTIGRAVITY_CONTROL if has_antigravity else "") + (COORDINATED_CONTROL if has_coordinated else "") + (COORDINATED_CODEX_CONTROL if has_codex_coordinated else "")
            checks = (CODEX_CHECK if has_codex else "") + (PROJECT_CHECK if has_project else "") + (DISPATCH_CHECK if has_dispatch else "") + (ANTIGRAVITY_CHECK if has_antigravity else "") + (COORDINATED_CHECK if has_coordinated else "") + (COORDINATED_CODEX_CHECK if has_codex_coordinated else "")
            source = source.replace("/* SCOPES_CONTROL */", controls)
            source = source.replace("/* SCOPES_CHECK */", checks)
            source = source.replace("/* SCOPES_DROP */", ("drop(antigravity_store);" if has_antigravity else "") + ("drop(codex_store);" if has_codex else ""))
            test.write_text(source, encoding="utf-8")
            env = os.environ.copy()
            env["CARGO_NET_OFFLINE"] = "true"
            # Each commit needs its own build artifacts. Otherwise two extracted
            # workspaces with the same crate name can reuse an unrelated build.
            env["CARGO_TARGET_DIR"] = str(REPO / "target" / "historical-pointer-probe" / commit)
            subprocess.run(
                ["cargo", "test", "-p", "seiri-core", "--locked", "--test", "adr0035_historical_pending"],
                cwd=snapshot,
                env=env,
                check=True,
            )


if __name__ == "__main__":
    main()
