use super::*;
use toml_edit::DocumentMut;

fn wanted(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}
fn from_toml(source: &str) -> Result<BTreeMap<String, String>, OverlayError> {
    let document: DocumentMut = source.parse().unwrap();
    desired(
        document
            .get("settings")
            .and_then(|item| item.as_table_like()),
    )
}

/// Applies `wanted` to `current` with the previous ownership; returns the new state.
fn step(
    current: Option<&[u8]>,
    pairs: &[(&str, &str)],
    owned: Option<&SettingsOwnership>,
) -> (Option<Vec<u8>>, Option<SettingsOwnership>) {
    let outcome = plan(current, &wanted(pairs), owned).unwrap();
    if let Some(bytes) = &outcome.bytes {
        let value: Value = serde_json::from_slice(bytes).unwrap();
        assert!(value.is_object());
    }
    (outcome.bytes, outcome.owned)
}

const FIXTURES: [&str; 8] = [
    "{\n  \"permissions\": {\n    \"allow\": [\"Bash(git status)\"]\n  },\n  \"feedbackSurveyState\": {\"lastShownTime\": 1}\n}\n",
    "{\r\n  \"theme\": \"dark\",\r\n  \"env\": {\"A\": \"b\"}\r\n}\r\n",
    "{\n\t\"hooks\": {},\n\t\"x\": [1, {\"y\": \"}\"}]\n}",
    "{\"a\":1,\"b\":\"q\\\"uote\"}",
    "{}",
    "{\n}\n",
    "  {\n  \"model\": \"opus\" ,\n  \"language\": \"de\"\n}  \n",
    "{\n  \"alwaysThinkingEnabled\": true\n}\n",
];

#[test]
fn none_to_profile_to_none_is_byte_identical() {
    for fixture in FIXTURES {
        let start = fixture.as_bytes();
        let (bytes, owned) = step(
            Some(start),
            &[("model", "\"sonnet\""), ("alwaysThinkingEnabled", "false")],
            None,
        );
        let bytes = bytes.unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["model"], "sonnet", "{fixture}");
        assert_eq!(value["alwaysThinkingEnabled"], false, "{fixture}");
        let (back, owned) = step(Some(&bytes), &[], owned.as_ref());
        assert_eq!(back.as_deref(), Some(start), "{fixture}");
        assert!(owned.is_none());
    }
}

#[test]
fn switching_a_to_b_to_a_is_byte_identical() {
    let a = [("model", "\"opus\""), ("language", "\"de\"")];
    let b = [("model", "\"sonnet\""), ("outputStyle", "\"Explanatory\"")];
    for fixture in FIXTURES {
        let start = fixture.as_bytes();
        let (one, owned_one) = step(Some(start), &a, None);
        let (two, owned_two) = step(one.as_deref(), &b, owned_one.as_ref());
        let (three, owned_three) = step(two.as_deref(), &a, owned_two.as_ref());
        assert_eq!(three, one, "{fixture}");
        assert_eq!(owned_three, owned_one, "{fixture}");
        let (back, owned) = step(three.as_deref(), &[], owned_three.as_ref());
        assert_eq!(back.as_deref(), Some(start), "{fixture}");
        assert!(owned.is_none());
    }
}

#[test]
fn other_bytes_stay_and_new_keys_follow_the_file_layout() {
    let start = FIXTURES[1];
    let (bytes, _) = step(Some(start.as_bytes()), &[("model", "\"sonnet\"")], None);
    assert_eq!(
        String::from_utf8(bytes.unwrap()).unwrap(),
        "{\r\n  \"theme\": \"dark\",\r\n  \"env\": {\"A\": \"b\"},\r\n  \"model\": \"sonnet\"\r\n}\r\n"
    );
}

#[test]
fn an_absent_file_is_created_and_deleted_again() {
    let (bytes, owned) = step(None, &[("model", "\"sonnet\"")], None);
    assert_eq!(
        bytes.as_deref(),
        Some(&b"{\n  \"model\": \"sonnet\"\n}\n"[..])
    );
    assert!(owned.as_ref().unwrap().created);
    let (back, owned) = step(bytes.as_deref(), &[], owned.as_ref());
    assert_eq!(back, None);
    assert!(owned.is_none());
}

#[test]
fn a_created_file_stays_when_claude_added_keys() {
    let (bytes, owned) = step(None, &[("model", "\"sonnet\"")], None);
    let edited = String::from_utf8(bytes.unwrap())
        .unwrap()
        .replace("\"sonnet\"\n", "\"sonnet\",\n  \"fastMode\": true\n");
    let (back, owned) = step(Some(edited.as_bytes()), &[], owned.as_ref());
    assert_eq!(back.as_deref(), Some(&b"{\n  \"fastMode\": true\n}\n"[..]));
    assert!(owned.is_none());
}

#[test]
fn a_key_changed_outside_seiri_is_released_or_retaken() {
    let start = b"{\n  \"model\": \"opus\"\n}\n";
    let (bytes, owned) = step(Some(start), &[("model", "\"sonnet\"")], None);
    let edited = String::from_utf8(bytes.unwrap())
        .unwrap()
        .replace("sonnet", "haiku");

    let released = plan(Some(edited.as_bytes()), &wanted(&[]), owned.as_ref()).unwrap();
    assert_eq!(released.bytes.as_deref(), Some(edited.as_bytes()));
    assert!(released.owned.is_none());
    assert_eq!(released.rows[0].action, "released");
    assert!(released.rows[0].changed_outside);

    let retaken = plan(
        Some(edited.as_bytes()),
        &wanted(&[("model", "\"sonnet\"")]),
        owned.as_ref(),
    )
    .unwrap();
    assert!(retaken.rows[0].changed_outside);
    let keys = retaken.owned.unwrap().keys;
    assert_eq!(keys[0].baseline.as_deref(), Some("\"haiku\""));
}

#[test]
fn a_removed_key_is_released_without_a_write() {
    let (bytes, owned) = step(Some(b"{\"a\": 1}"), &[("model", "\"sonnet\"")], None);
    assert_ne!(bytes.as_deref(), Some(&b"{\"a\": 1}"[..]));
    let outcome = plan(Some(b"{\"a\": 1}"), &wanted(&[]), owned.as_ref()).unwrap();
    assert_eq!(outcome.bytes.as_deref(), Some(&b"{\"a\": 1}"[..]));
    assert_eq!(outcome.rows[0].action, "released");
}

#[test]
fn an_existing_equal_value_is_owned_without_a_change() {
    let start = b"{\"model\": \"sonnet\"}";
    let outcome = plan(Some(start), &wanted(&[("model", "\"sonnet\"")]), None).unwrap();
    assert_eq!(outcome.bytes.as_deref(), Some(&start[..]));
    assert_eq!(outcome.rows[0].action, "unchanged");
    let owned = outcome.owned.unwrap();
    assert_eq!(owned.keys[0].baseline.as_deref(), Some("\"sonnet\""));
}

#[test]
fn files_seiri_cannot_edit_are_rejected() {
    for bad in [
        &b"[]"[..],
        b"\"x\"",
        b"{\"a\": 1, \"a\": 2}",
        b"{\"a\": 1,}",
        b"{// comment\n}",
        b"\xEF\xBB\xBF{}",
        b"{\"a\": \"\xFF\"}",
        b"",
    ] {
        assert_eq!(
            plan(Some(bad), &wanted(&[("model", "\"x\"")]), None).err(),
            Some(OverlayError::File)
        );
    }
}

#[test]
fn profile_keys_follow_the_allowlist() {
    assert_eq!(
        from_toml("[settings.claude]\nmodel = \"sonnet\"\nalwaysThinkingEnabled = false\nlanguage = \"Deutsch\"\noutputStyle = \"Explanatory\"\n").unwrap(),
        wanted(&[
            ("alwaysThinkingEnabled", "false"),
            ("language", "\"Deutsch\""),
            ("model", "\"sonnet\""),
            ("outputStyle", "\"Explanatory\""),
        ])
    );
    assert!(from_toml("name = \"x\"\n").unwrap().is_empty());
    assert!(from_toml("[settings.claude]\n[settings.codex]\n")
        .unwrap()
        .is_empty());
    for bad in [
        "[settings.claude]\nhooks = {}\n",
        "[settings.claude]\nenv = { A = \"b\" }\n",
        "[settings.claude]\napiKeyHelper = \"x\"\n",
        "[settings.claude]\nstatusLine = { type = \"command\", command = \"x\" }\n",
        "[settings.claude]\npermissions = { allow = [] }\n",
        "[settings.claude]\nmodel = 1\n",
        "[settings.claude]\nmodel = \"\"\n",
        "[settings.claude]\nmodel = \"a\\nb\"\n",
        "[settings.claude]\nalwaysThinkingEnabled = \"true\"\n",
        "[settings.claude]\nlanguage = \"de\\u202Eutsch\"\n",
        "[settings.claude]\nmodel = \"son\\u200Bnet\"\n",
        "[settings.claude.model]\nx = 1\n",
        "[settings.codex]\nmodel = \"x\"\n",
        "[settings]\nclaude = 1\n",
    ] {
        assert_eq!(from_toml(bad).err(), Some(OverlayError::Key), "{bad}");
    }
    let long = format!("[settings.claude]\nmodel = \"{}\"\n", "m".repeat(129));
    assert_eq!(from_toml(&long).err(), Some(OverlayError::Key));
}

#[test]
fn stored_ownership_is_validated() {
    let key = |key: &str, written: &str, baseline: Option<&str>| OwnedKey {
        key: key.into(),
        written: written.into(),
        baseline: baseline.map(Into::into),
    };
    let ownership = |keys| SettingsOwnership {
        created: false,
        keys,
    };
    assert!(ownership(vec![key("model", "\"a\"", Some(" \"b\""))]).valid());
    assert!(!ownership(vec![]).valid());
    assert!(!ownership(vec![key("hooks", "{}", None)]).valid());
    assert!(!ownership(vec![key("model", " \"a\"", None)]).valid());
    assert!(!ownership(vec![key("model", "\"a\"", Some("{"))]).valid());
    assert!(!ownership(vec![
        key("model", "\"a\"", None),
        key("model", "\"b\"", None)
    ])
    .valid());
}

#[test]
fn preview_rows_show_only_overlay_keys() {
    let start = b"{\"env\": {\"TOKEN\": \"secret-value\"}, \"model\": \"opus\"}";
    let outcome = plan(Some(start), &wanted(&[("model", "\"sonnet\"")]), None).unwrap();
    assert_eq!(
        outcome.rows,
        vec![SettingRow {
            key: "model".into(),
            current: Some("\"opus\"".into()),
            next: Some("\"sonnet\"".into()),
            action: "set",
            changed_outside: false,
        }]
    );
    let shown = serde_json::to_string(&outcome.rows).unwrap();
    assert!(!shown.contains("secret-value") && !shown.contains("TOKEN"));
}
