use super::*;

const RESOLVED_A: &[u8] = br#"{"type":"stdio","command":"a","args":["x"],"env":{"K":"v"}}"#;
const RESOLVED_B: &[u8] = br#"{"type":"http","url":"https://b.example","headers":{}}"#;
const CLAUDE: &[u8] = b"{\n  \"numStartups\": 3,\n  \"projects\": {\n    \"/p\": {}\n  }\n}\n";

/// The ownership that the activation state would keep after an outcome.
#[derive(Clone, Default)]
struct State {
    servers: Vec<(String, Vec<u8>, Option<Vec<u8>>)>,
    created: Option<(bool, bool)>,
}

fn wanted(servers: &[(&str, &[u8])]) -> BTreeMap<String, Bytes> {
    servers
        .iter()
        .map(|(name, value)| ((*name).to_owned(), Zeroizing::new(value.to_vec())))
        .collect()
}

/// Runs one switch and returns the new bytes, the new state and the rows.
fn switch(
    current: Option<&[u8]>,
    profile: &[(&str, &[u8])],
    state: &State,
) -> (Option<Vec<u8>>, State, Vec<McpRow>) {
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
        current,
        Scope::Global,
        &wanted(profile),
        &owned,
        state.created,
    )
    .unwrap();
    let bytes = outcome.bytes.as_ref().map(|bytes| bytes.to_vec());
    let servers = outcome
        .servers
        .iter()
        .map(|(name, baseline)| {
            let written = member(bytes.as_deref().unwrap(), Scope::Global, name)
                .unwrap()
                .unwrap();
            let baseline = match baseline {
                Baseline::Keep => state
                    .servers
                    .iter()
                    .find(|(owned, ..)| owned == name)
                    .and_then(|(.., baseline)| baseline.clone()),
                Baseline::Current => Some(
                    member(current.unwrap(), Scope::Global, name)
                        .unwrap()
                        .unwrap()
                        .to_vec(),
                ),
                Baseline::Absent => None,
            };
            (name.clone(), written.to_vec(), baseline)
        })
        .collect::<Vec<_>>();
    let created = (!servers.is_empty()).then_some((outcome.created_file, outcome.created_key));
    (bytes, State { servers, created }, outcome.rows)
}

fn actions(rows: &[McpRow]) -> Vec<(&str, &str, bool)> {
    rows.iter()
        .map(|row| (row.name.as_str(), row.action, row.changed_outside))
        .collect()
}

#[test]
fn none_to_a_to_none_and_a_b_a_are_byte_identical() {
    let none = State::default();
    let (a, state_a, rows) = switch(Some(CLAUDE), &[("a", RESOLVED_A)], &none);
    let a = a.unwrap();
    assert_eq!(actions(&rows), [("a", "add", false)]);
    let text = String::from_utf8(a.clone()).unwrap();
    assert!(text.starts_with("{\n  \"numStartups\": 3,\n  \"projects\": {\n    \"/p\": {}\n  },\n  \"mcpServers\": {\n    \"a\": {\n      \"type\": \"stdio\",\n"));
    assert!(text.contains("\"args\": [\n        \"x\"\n      ],"));
    assert!(text.ends_with("      }\n    }\n  }\n}\n"));
    serde_json::from_slice::<serde_json::Value>(&a).unwrap();

    let (back, state_none, rows) = switch(Some(&a), &[], &state_a);
    assert_eq!(actions(&rows), [("a", "remove", false)]);
    assert_eq!(back.unwrap(), CLAUDE);
    assert!(state_none.servers.is_empty());

    let (b, state_b, rows) = switch(Some(&a), &[("b", RESOLVED_B)], &state_a);
    assert_eq!(
        actions(&rows),
        [("a", "remove", false), ("b", "add", false)]
    );
    let (again, _, _) = switch(b.as_deref(), &[("a", RESOLVED_A)], &state_b);
    assert_eq!(again.unwrap(), a);

    let (both, state_both, _) =
        switch(Some(CLAUDE), &[("b", RESOLVED_B), ("a", RESOLVED_A)], &none);
    let (only_b, _, _) = switch(both.as_deref(), &[("b", RESOLVED_B)], &state_both);
    assert_eq!(only_b.unwrap(), b.unwrap());
}

#[test]
fn a_missing_file_is_created_and_deleted_again() {
    let (a, state, _) = switch(None, &[("a", RESOLVED_A)], &State::default());
    let a = a.unwrap();
    assert!(a.starts_with(b"{\n  \"mcpServers\": {\n    \"a\": {"));
    assert_eq!(state.created, Some((true, true)));
    let (back, _, _) = switch(Some(&a), &[], &state);
    assert_eq!(back, None);
    let (nothing, _, rows) = switch(None, &[], &State::default());
    assert_eq!((nothing, rows), (None, Vec::new()));
}

#[test]
fn an_existing_server_is_taken_over_and_restored_in_place() {
    let file = b"{\"x\":1,\"mcpServers\":{\"a\":{\"command\":\"old\"},\"z\":{\"url\":\"u\"}}}";
    let (taken, state, rows) = switch(
        Some(file),
        &[("a", RESOLVED_A), ("b", RESOLVED_B)],
        &State::default(),
    );
    assert_eq!(
        actions(&rows),
        [("a", "replace", false), ("b", "add", false)]
    );
    let taken = taken.unwrap();
    // A single-line file stays single-line.
    assert!(!taken.contains(&b'\n'));
    assert_eq!(
        member(&taken, Scope::Global, "a").unwrap().unwrap(),
        RESOLVED_A
    );
    assert_eq!(
        state.servers[0].2.as_deref(),
        Some(&br#"{"command":"old"}"#[..])
    );
    let (back, _, rows) = switch(Some(&taken), &[], &state);
    assert_eq!(
        actions(&rows),
        [("a", "restore", false), ("b", "remove", false)]
    );
    assert_eq!(back.unwrap(), file);
}

#[test]
fn an_empty_servers_object_and_crlf_files_round_trip() {
    let file = b"{\r\n  \"mcpServers\": {},\r\n  \"k\": true\r\n}\r\n";
    let (a, state, _) = switch(Some(file), &[("a", RESOLVED_B)], &State::default());
    let a = a.unwrap();
    assert!(a.starts_with(b"{\r\n  \"mcpServers\": {\r\n    \"a\": {\r\n      \"type\": \"http\","));
    assert!(!a
        .windows(2)
        .any(|pair| pair[1] == b'\n' && pair[0] != b'\r'));
    assert_eq!(state.created, Some((false, false)));
    let (back, _, _) = switch(Some(&a), &[], &state);
    assert_eq!(back.unwrap(), file);
}

#[test]
fn a_reformatted_value_is_no_change_and_an_edited_value_is_released() {
    let (a, state, _) = switch(Some(CLAUDE), &[("a", RESOLVED_A)], &State::default());
    let a = a.unwrap();
    // Claude Code rewrites the file with other whitespace and a new key.
    let compact = String::from_utf8(a.clone())
        .unwrap()
        .replace("\n", "")
        .replace("  ", "");
    let compact = compact
        .replacen("{", "{\"tipsHistory\":{},", 1)
        .into_bytes();
    let (same_file, _, rows) = switch(Some(&compact), &[("a", RESOLVED_A)], &state);
    assert_eq!(actions(&rows), [("a", "unchanged", false)]);
    assert_eq!(same_file.unwrap(), compact);
    let (removed, _, _) = switch(Some(&compact), &[], &state);
    let removed = removed.unwrap();
    assert!(member(&removed, Scope::Global, "a").unwrap().is_none());
    assert!(removed.starts_with(b"{\"tipsHistory\":{},"));

    let edited = String::from_utf8(a)
        .unwrap()
        .replace("\"x\"", "\"y\"")
        .into_bytes();
    let (kept, released, rows) = switch(Some(&edited), &[], &state);
    assert_eq!(actions(&rows), [("a", "released", true)]);
    assert_eq!(kept.unwrap(), edited);
    assert!(released.servers.is_empty());
    let (replaced, state, rows) = switch(Some(&edited), &[("a", RESOLVED_A)], &state);
    assert_eq!(actions(&rows), [("a", "replace", true)]);
    let (back, _, _) = switch(replaced.as_deref(), &[], &state);
    assert_eq!(
        back.unwrap(),
        edited,
        "the edited value is the new baseline"
    );
}

#[test]
fn invalid_files_are_rejected() {
    for file in [
        &b"[]"[..],
        b"{\"a\":1,\"a\":2}",
        b"{\"mcpServers\":[]}",
        b"{\"mcpServers\":{\"a\":{},\"a\":{}}}",
        b"{\"a\":1",
        b"{\"a\":1} x",
    ] {
        assert!(
            plan(Some(file), Scope::Global, &wanted(&[]), &[], None).is_err(),
            "{file:?}"
        );
    }
}

#[test]
fn same_json_ignores_only_whitespace_outside_strings() {
    assert!(same_json(b"{ \"a\" : [1, 2] }", b"{\"a\":[1,2]}"));
    assert!(!same_json(b"{\"a\":\"x y\"}", b"{\"a\":\"xy\"}"));
    assert!(!same_json(b"{\"a\":\"\\\" \"}", b"{\"a\":\"\\\"\"}"));
    assert!(!same_json(b"{\"a\":1}", b"{\"a\":1,\"b\":2}"));
}

#[test]
fn revert_undoes_only_the_servers_of_the_transaction() {
    let (after, _, _) = switch(Some(CLAUDE), &[("a", RESOLVED_A)], &State::default());
    let after = after.unwrap();
    // Claude Code changes a counter after the switch.
    let current = String::from_utf8(after.clone())
        .unwrap()
        .replace("\"numStartups\": 3", "\"numStartups\": 4");
    let reverted = revert(
        Some(CLAUDE),
        Some(&after),
        current.as_bytes(),
        Scope::Global,
    )
    .unwrap();
    assert_eq!(
        reverted.as_slice(),
        String::from_utf8(CLAUDE.to_vec())
            .unwrap()
            .replace("3", "4")
            .as_bytes()
    );
    let edited = current.replace("\"x\"", "\"y\"");
    assert!(revert(Some(CLAUDE), Some(&after), edited.as_bytes(), Scope::Global).is_none());
}

mod project;
