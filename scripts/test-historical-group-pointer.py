"""Run a synthetic pending-pointer probe against explicit local Git revisions.

This probes Claude apply/recovery and, where present, the legacy Claude MCP
release entry point. It does not choose supported versions, cover all release
entry points, or approve a future group-pointer format. Cargo runs offline;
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
    for pointer in [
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
        assert_eq!(fs::read(&path).unwrap(), pointer);
        assert_eq!(fs::read(&marker).unwrap(), b"1");
        assert_eq!(fs::read(&live).unwrap(), b"original");
    }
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
            source = TEST.replace("/* RELEASE_TYPES */", RELEASE_TYPES if has_release else "")
            source = source.replace("/* RELEASE_CHECK */", RELEASE_CHECK if has_release else "")
            source = source.replace("/* RELEASE_CONTROL */", RELEASE_CONTROL if has_release else "")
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
