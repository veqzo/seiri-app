//! Pure tray logic: the menu model, menu event ids and the pending navigation target.
//! The tray never applies, undoes or recovers anything (docs/p1-tray.md). The native
//! glue lives in `tray_native`.
use seiri_core::session_detect::SessionScan;
use serde::Serialize;
use std::sync::Mutex;

/// The design shows six profiles (DESIGN.md 6.8).
pub const MAX_PROFILES: usize = 6;
const PROFILE_PREFIX: &str = "profile:";
const OPEN: &str = "open";
const DOCTOR: &str = "doctor";
const QUIT: &str = "quit";

/// What the menu shows. Names, counts and fixed text only; never a path or a value.
pub struct Inputs<'a> {
    pub profiles: &'a [String],
    pub active: Option<&'a str>,
    pub startup_tokens: Option<usize>,
    pub sessions: SessionScan,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Entry {
    Header(String),
    Profile {
        id: String,
        label: String,
        checked: bool,
    },
    Separator,
    Action {
        id: &'static str,
        label: &'static str,
    },
    Footer(String),
}

pub fn menu(inputs: &Inputs) -> Vec<Entry> {
    let header = match (inputs.active, inputs.startup_tokens) {
        (Some(name), Some(tokens)) => format!("Active: {name} · {tokens} tokens"),
        (Some(name), None) => format!("Active: {name}"),
        (None, _) => "No active profile".to_string(),
    };
    let mut entries = vec![Entry::Header(header)];
    entries.extend(
        inputs
            .profiles
            .iter()
            .take(MAX_PROFILES)
            .map(|name| Entry::Profile {
                id: format!("{PROFILE_PREFIX}{name}"),
                label: name.clone(),
                checked: inputs.active == Some(name.as_str()),
            }),
    );
    entries.extend([
        Entry::Separator,
        Entry::Action {
            id: OPEN,
            label: "Open Seiri",
        },
        Entry::Action {
            id: DOCTOR,
            label: "Doctor",
        },
        Entry::Separator,
        Entry::Action {
            id: QUIT,
            label: "Quit Seiri",
        },
    ]);
    if let Some(footer) = footer(inputs.sessions) {
        entries.push(Entry::Separator);
        entries.push(Entry::Footer(footer));
    }
    entries
}

fn footer(sessions: SessionScan) -> Option<String> {
    const TAIL: &str = "A switch applies to newly started sessions only.";
    match (sessions.running, sessions.unverified) {
        (0, false) => None,
        (0, true) => Some(format!("Running sessions could not be verified. {TAIL}")),
        (1, _) => Some(format!("1 Claude Code session is running. {TAIL}")),
        (count, _) => Some(format!("{count} Claude Code sessions are running. {TAIL}")),
    }
}

/// A validated menu event. The profile name is still untrusted until the store confirms it.
#[derive(Debug, Eq, PartialEq)]
pub enum Event {
    Open,
    Doctor,
    Quit,
    Profile(String),
}

/// Unknown ids are ignored.
pub fn parse_event(id: &str) -> Option<Event> {
    match id {
        OPEN => Some(Event::Open),
        DOCTOR => Some(Event::Doctor),
        QUIT => Some(Event::Quit),
        _ => id
            .strip_prefix(PROFILE_PREFIX)
            .filter(|name| !name.is_empty())
            .map(|name| Event::Profile(name.to_string())),
    }
}

/// Where the main window goes when the tray asks. Names only, never a path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Target {
    Profile { name: String },
    Doctor,
}

/// One pending target. A later request replaces an earlier one.
#[derive(Default)]
pub struct Navigation(Mutex<Option<Target>>);
impl Navigation {
    pub fn set(&self, target: Target) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(target);
        }
    }
    pub fn take(&self) -> Result<Option<Target>, String> {
        self.0
            .lock()
            .map(|mut slot| slot.take())
            .map_err(|_| "Tray navigation is unavailable. Restart Seiri.".to_string())
    }
}

/// Returns the pending tray target once and clears it.
#[tauri::command]
pub fn take_tray_navigation(
    navigation: tauri::State<'_, Navigation>,
) -> Result<Option<Target>, String> {
    navigation.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }
    fn inputs<'a>(
        profiles: &'a [String],
        active: Option<&'a str>,
        tokens: Option<usize>,
        running: usize,
        unverified: bool,
    ) -> Inputs<'a> {
        Inputs {
            profiles,
            active,
            startup_tokens: tokens,
            sessions: SessionScan {
                running,
                unverified,
            },
        }
    }
    fn profile_entries(entries: &[Entry]) -> Vec<(&str, bool)> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Profile { label, checked, .. } => Some((label.as_str(), *checked)),
                _ => None,
            })
            .collect()
    }
    fn footer_of(entries: Vec<Entry>) -> Option<String> {
        entries.into_iter().find_map(|entry| match entry {
            Entry::Footer(text) => Some(text),
            _ => None,
        })
    }

    #[test]
    fn active_profile_is_checked_and_named_in_the_header() {
        let list = names(&["backend", "docs"]);
        let entries = menu(&inputs(&list, Some("docs"), Some(1200), 0, false));
        assert_eq!(
            entries[0],
            Entry::Header("Active: docs · 1200 tokens".into())
        );
        assert_eq!(
            profile_entries(&entries),
            vec![("backend", false), ("docs", true)]
        );
    }

    #[test]
    fn header_without_tokens_or_active_profile() {
        let list = names(&["a"]);
        assert_eq!(
            menu(&inputs(&list, Some("a"), None, 0, false))[0],
            Entry::Header("Active: a".into())
        );
        let entries = menu(&inputs(&list, None, Some(5), 0, false));
        assert_eq!(entries[0], Entry::Header("No active profile".into()));
        assert_eq!(profile_entries(&entries), vec![("a", false)]);
    }

    #[test]
    fn at_most_six_profiles_in_list_order() {
        let list = names(&["a", "b", "c", "d", "e", "f", "g", "h"]);
        let entries = menu(&inputs(&list, Some("h"), None, 0, false));
        let shown = profile_entries(&entries);
        assert_eq!(shown.len(), MAX_PROFILES);
        assert_eq!(shown[5].0, "f");
        assert!(shown.iter().all(|(_, checked)| !checked));
    }

    #[test]
    fn fixed_actions_follow_the_profiles() {
        let entries = menu(&inputs(&[], None, None, 0, false));
        let actions: Vec<_> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Action { id, label } => Some((*id, *label)),
                _ => None,
            })
            .collect();
        assert_eq!(
            actions,
            vec![
                ("open", "Open Seiri"),
                ("doctor", "Doctor"),
                ("quit", "Quit Seiri")
            ]
        );
        assert_eq!(footer_of(entries), None);
    }

    #[test]
    fn session_footer_states_running_and_unverified_sessions() {
        let footer =
            |running, unverified| footer_of(menu(&inputs(&[], None, None, running, unverified)));
        assert_eq!(footer(0, false), None);
        assert!(footer(1, false)
            .unwrap()
            .starts_with("1 Claude Code session is running."));
        assert!(footer(3, false)
            .unwrap()
            .starts_with("3 Claude Code sessions are running."));
        assert!(footer(0, true).unwrap().contains("could not be verified"));
        assert!(footer(2, true)
            .unwrap()
            .contains("newly started sessions only"));
    }

    #[test]
    fn labels_hold_only_names_counts_and_fixed_text() {
        let list = names(&["work"]);
        let entries = menu(&inputs(&list, Some("work"), Some(7), 2, true));
        for entry in &entries {
            let text = match entry {
                Entry::Header(text) | Entry::Footer(text) => text.as_str(),
                Entry::Profile { label, .. } => label,
                Entry::Action { label, .. } => label,
                Entry::Separator => continue,
            };
            assert!(!text.contains(['/', '\\']), "{text}");
        }
    }

    #[test]
    fn events_are_validated() {
        assert_eq!(parse_event("open"), Some(Event::Open));
        assert_eq!(parse_event("doctor"), Some(Event::Doctor));
        assert_eq!(parse_event("quit"), Some(Event::Quit));
        assert_eq!(
            parse_event("profile:work"),
            Some(Event::Profile("work".into()))
        );
        assert_eq!(parse_event("profile:"), None);
        assert_eq!(parse_event("apply"), None);
        assert_eq!(parse_event(""), None);
        assert_eq!(parse_event("OPEN"), None);
    }

    #[test]
    fn profile_ids_round_trip_through_the_menu() {
        let list = names(&["work"]);
        let entries = menu(&inputs(&list, None, None, 0, false));
        let id = entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Profile { id, .. } => Some(id.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(parse_event(&id), Some(Event::Profile("work".into())));
    }

    #[test]
    fn navigation_is_returned_once_and_the_latest_wins() {
        let navigation = Navigation::default();
        assert_eq!(navigation.take(), Ok(None));
        navigation.set(Target::Doctor);
        navigation.set(Target::Profile {
            name: "work".into(),
        });
        assert_eq!(
            navigation.take(),
            Ok(Some(Target::Profile {
                name: "work".into()
            }))
        );
        assert_eq!(navigation.take(), Ok(None));
    }
}
