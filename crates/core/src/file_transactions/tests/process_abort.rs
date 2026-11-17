//! Real process termination after pointer publication, not a power-loss test.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn process_abort_child() {
    let Some(root) = std::env::var_os("SEIRI_PROCESS_PROBE_ROOT") else {
        return;
    };
    let id = std::env::var("SEIRI_PROCESS_PROBE_ID").unwrap();
    let dir = safe_fs::open_root(PathBuf::from(root).as_path()).unwrap();
    let pointer = serde_json::to_vec(&Pending {
        skill_root: None,
        agent: None,
        id,
        project: None,
        identity: None,
    })
    .unwrap();
    atomic_file_with(&dir, PENDING, &pointer, true, || {
        println!("SEIRI_PROCESS_PROBE_READY");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(30));
        panic!("parent failed to terminate child");
    })
    .unwrap();
}

#[test]
fn recovery_after_process_termination_at_pending_publication() {
    let fixture = Fixture::new();
    let record = fixture
        .store()
        .apply(vec![fixture.change("new", None, Some(b"new"))])
        .unwrap();
    // Reconstruct a prepared archive before its first target mutation.
    fs::remove_file(fixture.record_path(&record.id).join("completed")).unwrap();
    fs::remove_file(fixture.0.join("claude/commands/new.md")).unwrap();
    let mut child = ChildGuard(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "file_transactions::tests::process_abort::process_abort_child",
                "--nocapture",
            ])
            .env("SEIRI_PROCESS_PROBE_ROOT", fixture.0.join("seiri"))
            .env("SEIRI_PROCESS_PROBE_ID", &record.id)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let output = BufReader::new(child.0.stdout.take().unwrap());
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in output.lines() {
            match line {
                Ok(line) if line.contains("SEIRI_PROCESS_PROBE_READY") => {
                    let _ = sender.send(());
                    return;
                }
                Ok(_) => (),
                Err(_) => return,
            }
        }
    });
    receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("child did not reach pointer publication");
    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
    let store = fixture.store();
    assert_eq!(store.pending().unwrap().unwrap().id, record.id);
    assert!(matches!(store.recover().unwrap(), Recovery::RolledBack(_)));
    assert!(store.pending().unwrap().is_none());
    assert!(!fixture.0.join("claude/commands/new.md").exists());
}
