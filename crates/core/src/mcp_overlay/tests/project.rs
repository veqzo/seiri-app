//! Project scope: `projects.<key>.mcpServers` ([ADR 0027]).
use super::*;

const PROJECTS: &[u8] = b"{\n  \"numStartups\": 3,\n  \"mcpServers\": {\n    \"g\": {\"command\": \"x\"}\n  },\n  \"projects\": {\n    \"C:/Users/me/repo\": {\n      \"allowedTools\": [],\n      \"hasTrust\": true\n    },\n    \"C:/other\": {}\n  }\n}\n";
const KEYED: Scope<'static> = Scope::Project {
    key: "C:/Users/me/repo",
    fold: false,
};

fn at(key: &str) -> Scope<'_> {
    Scope::Project { key, fold: false }
}

fn project_value(bytes: &[u8], key: &str) -> serde_json::Value {
    serde_json::from_slice::<serde_json::Value>(bytes).unwrap()["projects"][key].clone()
}

/// One project-scope switch; returns the new bytes and the ownership that follows.
fn project_switch(
    current: &[u8],
    scope: Scope<'_>,
    profile: &[(&str, &[u8])],
    state: &State,
) -> (Vec<u8>, State) {
    let owned: Vec<Owned<'_>> = state
        .servers
        .iter()
        .map(|(name, written, baseline)| Owned {
            name,
            written,
            baseline: baseline.as_deref(),
        })
        .collect();
    let outcome = plan(
        Some(current),
        scope,
        &wanted(profile),
        &owned,
        state.created,
    )
    .unwrap();
    assert!(!outcome.created_file);
    let bytes = outcome.bytes.as_ref().unwrap().to_vec();
    let servers = outcome
        .servers
        .iter()
        .map(|(name, baseline)| {
            let written = member(&bytes, scope, name).unwrap().unwrap().to_vec();
            let baseline = match baseline {
                Baseline::Keep => state
                    .servers
                    .iter()
                    .find(|(owned, ..)| owned == name)
                    .and_then(|(.., baseline)| baseline.clone()),
                Baseline::Current => member(current, scope, name).unwrap().map(<[u8]>::to_vec),
                Baseline::Absent => None,
            };
            (name.clone(), written, baseline)
        })
        .collect::<Vec<_>>();
    let created = (!servers.is_empty()).then_some((outcome.created_file, outcome.created_key));
    (bytes, State { servers, created })
}

#[test]
fn claude_key_uses_the_windows_form_and_leaves_other_paths_alone() {
    assert_eq!(claude_key("c:\\Users\\me\\repo"), "C:/Users/me/repo");
    assert_eq!(claude_key("C:\\Users\\me\\repo\\"), "C:/Users/me/repo");
    assert_eq!(claude_key("d:/x/"), "D:/x");
    assert_eq!(claude_key("C:\\"), "C:/");
    assert_eq!(claude_key("/home/me/my\\repo/"), "/home/me/my\\repo");
    assert!(key_matches("c:/users/ME/repo", "C:/Users/me/repo", true));
    assert!(!key_matches("c:/users/ME/repo", "C:/Users/me/repo", false));
}

#[test]
fn a_project_server_is_added_and_removed_byte_identical() {
    let (added, state) = project_switch(PROJECTS, KEYED, &[("a", RESOLVED_A)], &State::default());
    let value = project_value(&added, "C:/Users/me/repo");
    assert_eq!(value["hasTrust"], true);
    assert_eq!(value["mcpServers"]["a"]["command"], "a");
    let whole: serde_json::Value = serde_json::from_slice(&added).unwrap();
    assert_eq!(
        whole["mcpServers"],
        serde_json::json!({"g": {"command": "x"}})
    );
    assert_eq!(project_value(&added, "C:/other"), serde_json::json!({}));
    let text = String::from_utf8(added.clone()).unwrap();
    assert!(text.contains(
        "      \"hasTrust\": true,\n      \"mcpServers\": {\n        \"a\": {\n          \"type\": \"stdio\","
    ));
    let (back, _) = project_switch(&added, KEYED, &[], &state);
    assert_eq!(back, PROJECTS);
}

#[test]
fn an_empty_project_member_gets_a_layout_and_collapses_again() {
    let (added, state) = project_switch(
        PROJECTS,
        at("C:/other"),
        &[("a", RESOLVED_A)],
        &State::default(),
    );
    let text = String::from_utf8(added.clone()).unwrap();
    assert!(text.contains("\"C:/other\": {\n      \"mcpServers\": {\n        \"a\": {"));
    assert_eq!(project_value(&added, "C:/Users/me/repo")["hasTrust"], true);
    let (back, _) = project_switch(&added, at("C:/other"), &[], &state);
    assert_eq!(back, PROJECTS);
}

#[test]
fn an_existing_project_servers_member_keeps_foreign_servers_and_the_baseline() {
    let file = b"{\"projects\":{\"/p\":{\"mcpServers\":{\"a\":{\"command\":\"mine\"},\"z\":{}},\"k\":1}},\"mcpServers\":{\"a\":{\"command\":\"global\"}}}";
    let (taken, state) = project_switch(file, at("/p"), &[("a", RESOLVED_A)], &State::default());
    let value = project_value(&taken, "/p");
    assert_eq!(value["mcpServers"]["a"]["command"], "a");
    assert_eq!(value["mcpServers"]["z"], serde_json::json!({}));
    let whole: serde_json::Value = serde_json::from_slice(&taken).unwrap();
    assert_eq!(whole["mcpServers"]["a"]["command"], "global");
    let (back, _) = project_switch(&taken, at("/p"), &[], &state);
    assert_eq!(back, file);
}

#[test]
fn a_project_scope_blocks_a_missing_or_ambiguous_member() {
    let check = |file: &[u8], key| check_project(Some(file), at(key));
    assert_eq!(check(PROJECTS, "C:/Users/me"), Err(ScopeError::Missing));
    assert_eq!(
        check(PROJECTS, "C:/Users/me/repo/sub"),
        Err(ScopeError::Missing)
    );
    assert_eq!(
        check(PROJECTS, "C:/users/me/repo"),
        Err(ScopeError::Missing)
    );
    assert_eq!(check(b"{\"a\":1}", "C:/x"), Err(ScopeError::Missing));
    assert_eq!(check_project(None, KEYED), Err(ScopeError::Missing));
    assert_eq!(check(PROJECTS, "C:/Users/me/repo"), Ok(()));
    let variants = b"{\"projects\":{\"C:/Repo\":{},\"c:/repo\":{}}}";
    let fold = |fold| {
        check_project(
            Some(variants),
            Scope::Project {
                key: "C:/Repo",
                fold,
            },
        )
    };
    assert_eq!(fold(true), Err(ScopeError::Ambiguous));
    assert_eq!(fold(false), Ok(()));
}

#[test]
fn a_project_scope_blocks_duplicate_keys_at_every_level() {
    for file in [
        &b"{\"projects\":{\"/p\":{}},\"projects\":{}}"[..],
        b"{\"projects\":{\"/p\":{},\"\\u002fp\":{}}}",
        b"{\"projects\":{\"/p\":{\"mcpServers\":{},\"mcpServers\":{}}}}",
        b"{\"projects\":{\"/p\":{\"mcpServers\":{\"a\":{},\"a\":{}}}}}",
        b"{\"projects\":{\"/p\":{\"mcpServers\":[]}}}",
        b"{\"projects\":{\"/p\":[]}}",
        b"{\"projects\":[]}",
    ] {
        assert_eq!(
            check_project(Some(file), at("/p")),
            Err(ScopeError::File),
            "{file:?}"
        );
        assert!(plan(
            Some(file),
            at("/p"),
            &wanted(&[("a", RESOLVED_A)]),
            &[],
            None
        )
        .is_err());
    }
    assert!(plan(None, at("/p"), &wanted(&[("a", RESOLVED_A)]), &[], None).is_err());
}

#[test]
fn a_project_revert_touches_only_the_project_servers() {
    let (after, _) = project_switch(PROJECTS, KEYED, &[("a", RESOLVED_A)], &State::default());
    let moved = |text: &[u8]| {
        String::from_utf8(text.to_vec())
            .unwrap()
            .replace("\"numStartups\": 3", "\"numStartups\": 4")
            .replace("{\"command\": \"x\"}", "{\"command\": \"y\"}")
    };
    let current = moved(&after);
    let reverted = revert(Some(PROJECTS), Some(&after), current.as_bytes(), KEYED).unwrap();
    assert_eq!(
        String::from_utf8(reverted.to_vec()).unwrap(),
        moved(PROJECTS)
    );
    // The global scope sees no change between the two sides, so it reverts nothing.
    let global = revert(
        Some(PROJECTS),
        Some(&after),
        current.as_bytes(),
        Scope::Global,
    )
    .unwrap();
    assert_eq!(global.as_slice(), current.as_bytes());
    let edited = current.replace("\"command\": \"a\"", "\"command\": \"b\"");
    assert!(revert(Some(PROJECTS), Some(&after), edited.as_bytes(), KEYED).is_none());
}
