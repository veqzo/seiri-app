//! Running Claude Code session detection (P1-AC4). Metadata only: the scan reads the
//! `pid` of small registry files and asks the OS whether that process lives. It never
//! opens transcripts, credentials or history and starts no process.
use crate::safe_fs;
use cap_std::fs::Dir;
use serde::Deserialize;
use std::path::Path;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

const MAX_ENTRIES: usize = 256;
const MAX_FILE: usize = 64 * 1024;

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
    // Same guarded, no-follow reader as every other agent-folder read (P1-AC6).
    let dir = match safe_fs::open_root(claude)
        .and_then(|root| safe_fs::open_dir(&root, Path::new("sessions")))
    {
        Ok(dir) => dir,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return SessionScan::default()
        }
        Err(_) => return unverified(),
    };
    let Ok(entries) = dir.entries() else {
        return unverified();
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
        let name = entry.file_name();
        let name = Path::new(&name);
        if name.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        match read_pid(&dir, name) {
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

fn read_pid(dir: &Dir, name: &Path) -> Option<u32> {
    let bytes = safe_fs::read(dir, name, MAX_FILE).ok()?;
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
        // Canonical temp root: the guarded reader rejects symlinked parents such as macOS `/var`.
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("seiri-session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        dir
    }

    #[test]
    fn missing_directory_is_no_session() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join("seiri-session-none-missing");
        assert_eq!(scan(&dir), SessionScan::default());
    }

    #[test]
    fn live_pid_counts_and_dead_pid_does_not() {
        let dir = home("live");
        // Keep entry-counting independent of OS process enumeration and PID lifetime.
        let live = 41;
        let dead = 42;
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
            scan_with(&dir, &|pids| pids.iter().map(|pid| *pid == live).collect()),
            SessionScan {
                running: 1,
                unverified: false
            }
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn current_process_is_alive() {
        assert_eq!(alive(&[std::process::id()]), vec![true]);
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

    #[test]
    fn credential_named_entry_is_never_parsed() {
        let dir = home("guard");
        std::fs::write(dir.join("sessions/.credentials.json"), r#"{"pid":1}"#).unwrap();
        let result = scan_with(&dir, &|pids| vec![true; pids.len()]);
        assert_eq!(
            result,
            SessionScan {
                running: 0,
                unverified: true
            }
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_entry_is_not_followed() {
        let dir = home("link");
        std::fs::write(dir.join("target"), r#"{"pid":1}"#).unwrap();
        std::os::unix::fs::symlink(dir.join("target"), dir.join("sessions/1.json")).unwrap();
        let result = scan_with(&dir, &|pids| vec![true; pids.len()]);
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
