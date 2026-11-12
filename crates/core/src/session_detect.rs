//! Running Claude Code session detection (P1-AC4). Metadata only: the scan reads the
//! `pid` of small registry files and asks the OS whether that process lives. It never
//! opens transcripts, credentials or history and starts no process.
use serde::Deserialize;
use std::path::Path;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

const MAX_ENTRIES: usize = 256;
const MAX_FILE: u64 = 64 * 1024;

/// `running` counts live registry entries. `unverified` is set when the registry
/// could not be read completely, so callers warn instead of assuming no session.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SessionScan {
    pub running: usize,
    pub unverified: bool,
}

#[derive(Deserialize)]
struct Entry {
    pid: u32,
}

/// Scans `<claude>/sessions/<pid>.json`. A missing directory means no session.
pub fn scan(claude: &Path) -> SessionScan {
    scan_with(claude, &|pids| alive(pids))
}

fn scan_with(claude: &Path, alive: &dyn Fn(&[u32]) -> Vec<bool>) -> SessionScan {
    let dir = claude.join("sessions");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return SessionScan::default()
        }
        Err(_) => return unverified(),
    };
    let mut pids = Vec::new();
    let mut unverified_flag = false;
    for (seen, entry) in entries.enumerate() {
        if seen >= MAX_ENTRIES {
            unverified_flag = true;
            break;
        }
        let Ok(entry) = entry else {
            unverified_flag = true;
            continue;
        };
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        match read_pid(&path) {
            Some(pid) if pid > 0 => pids.push(pid),
            _ => unverified_flag = true,
        }
    }
    pids.sort_unstable();
    pids.dedup();
    let running = alive(&pids).into_iter().filter(|live| *live).count();
    SessionScan {
        running,
        unverified: unverified_flag,
    }
}

fn unverified() -> SessionScan {
    SessionScan {
        running: 0,
        unverified: true,
    }
}

fn read_pid(path: &Path) -> Option<u32> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice::<Entry>(&bytes).ok().map(|e| e.pid)
}

fn alive(pids: &[u32]) -> Vec<bool> {
    if pids.is_empty() {
        return vec![];
    }
    let targets: Vec<Pid> = pids.iter().map(|pid| Pid::from_u32(*pid)).collect();
    // Fail safe: when the OS refuses the query, assume each registered session lives.
    let Ok(mut system) = System::new() else {
        return vec![true; pids.len()];
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&targets),
        true,
        ProcessRefreshKind::nothing(),
    );
    targets
        .iter()
        .map(|pid| system.process(*pid).is_some())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("seiri-session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        dir
    }

    #[test]
    fn missing_directory_is_no_session() {
        let dir = std::env::temp_dir().join("seiri-session-none-missing");
        assert_eq!(scan(&dir), SessionScan::default());
    }

    #[test]
    fn live_pid_counts_and_dead_pid_does_not() {
        let dir = home("live");
        let live = std::process::id();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let dead = child.id();
        child.wait().unwrap();
        std::fs::write(
            dir.join(format!("sessions/{live}.json")),
            format!(r#"{{"pid":{live},"x":1}}"#),
        )
        .unwrap();
        std::fs::write(
            dir.join(format!("sessions/{dead}.json")),
            format!(r#"{{"pid":{dead}}}"#),
        )
        .unwrap();
        assert_eq!(
            scan(&dir),
            SessionScan {
                running: 1,
                unverified: false
            }
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn malformed_entry_is_unverified() {
        let dir = home("bad");
        std::fs::write(dir.join("sessions/0.json"), r#"{"pid":0}"#).unwrap();
        std::fs::write(dir.join("sessions/1.json"), "not json").unwrap();
        let result = scan_with(&dir, &|pids| vec![false; pids.len()]);
        assert_eq!(
            result,
            SessionScan {
                running: 0,
                unverified: true
            }
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Opt-in: run inside a live Claude Code session with
    /// `cargo test -p seiri-core --lib real_registry -- --ignored`.
    #[test]
    #[ignore = "needs a running Claude Code session on this machine"]
    fn real_registry_reports_running_session() {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .expect("home variable");
        let result = scan(&std::path::Path::new(&home).join(".claude"));
        assert!(result.running >= 1, "{result:?}");
    }
}
