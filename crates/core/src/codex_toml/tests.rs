//! Fake values only. `toml_edit` appears here, never in production code.
use super::*;
use toml_edit::DocumentMut;

fn names(text: &str) -> Vec<String> {
    scan(text.as_bytes())
        .unwrap()
        .names
        .into_iter()
        .collect::<Vec<_>>()
}
fn unsupported(bytes: &[u8]) {
    assert_eq!(
        scan(bytes).unwrap_err(),
        TomlError::Unsupported,
        "{bytes:?}"
    );
}
fn s(text: &str) -> Secret {
    Zeroizing::new(text.to_owned())
}
fn stdio(name: &str, command: &str, args: &[&str], env: &[(&str, &str)]) -> ServerSpec {
    ServerSpec {
        name: name.into(),
        transport: ServerTransport::Stdio {
            command: s(command),
            args: args.iter().map(|a| s(a)).collect(),
            env: env.iter().map(|(k, v)| (s(k), s(v))).collect(),
        },
    }
}
fn http(name: &str, url: &str, headers: &[(&str, &str)]) -> ServerSpec {
    ServerSpec {
        name: name.into(),
        transport: ServerTransport::Http {
            url: s(url),
            headers: headers.iter().map(|(k, v)| (s(k), s(v))).collect(),
        },
    }
}
fn block(servers: &[ServerSpec], ending: LineEnding) -> Zeroizing<Vec<u8>> {
    render_block(servers, ending).unwrap()
}

#[test]
fn finds_names_in_every_supported_layout() {
    assert_eq!(
        names("[mcp_servers.x]\ncommand = \"a\"\n[mcp_servers.x.env]\nK = \"v\"\n"),
        ["x"]
    );
    assert_eq!(names("[mcp_servers.x.env]\nK = \"v\"\n"), ["x"]);
    assert_eq!(
        names("[mcp_servers.\"y z\"]\n[ mcp_servers . 'q' ]\n"),
        ["q", "y z"]
    );
    assert_eq!(
        names("[\"mcp_servers\".a]\n['mcp_servers'.b]\n[\"mcp\\u005fservers\".c]\n"),
        ["a", "b", "c"]
    );
    assert_eq!(
        names("[mcp_servers]\nx = { command = \"a\", args = [\"1\"] }\n\"y\".command = \"b\"\n"),
        ["x", "y"]
    );
    assert_eq!(
        names("[profiles.p.mcp_servers.z]\n[mcp_servers_x.q]\n[a.mcp_servers]\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        names("[projects.\"C:\\\\Users\\\\x\"]\ntrust = \"trusted\"\n"),
        Vec::<String>::new()
    );
    assert_eq!(names("[mcp_servers.x]\r\ncommand = \"a\"\r\n"), ["x"]);
    assert_eq!(names(""), Vec::<String>::new());
}

#[test]
fn classifies_all_value_forms_without_reading_them() {
    let text = concat!(
        "a = 1\nb = -2.5e3\nc = true\nd = inf\ne = 1979-05-27 07:32:00\nf = 07:32:00\n",
        "g = \"x\\\"y\"\nh = 'l'\ni = \"\"\"\n[mcp_servers.fake]\n\"\"\"\n",
        "j = '''\n[mcp_servers.fake2]\n'''\nk = \"\"\"say \"hi\"\"\"\"\n",
        "l = [\n  \"[mcp_servers.fake3]\", # ] c\n  1,\n]\nm = { a = 1, b = { c = [1, 2] } }\n",
        "n = \"\"\"\\\n   folded\"\"\"\n# [mcp_servers.fake4]\n[mcp_servers.real]\n"
    );
    assert_eq!(names(text), ["real"]);
}

#[test]
fn fails_closed_on_unsupported_layouts() {
    for text in [
        "mcp_servers.x.command = \"a\"\n",
        "mcp_servers = { x = { command = \"a\" } }\n",
        "mcp_servers = []\n",
        "mcp_servers = 5\n",
        "[[mcp_servers]]\n",
        "[[mcp_servers.x]]\n",
        "[mcp_servers.\"x\\u0041\"]\n",
        "[mcp_servers.x]\n[mcp_servers.x]\n",
        "[mcp_servers]\nx = {}\nx.y = 1\n",
        "a = {\n b = 1 }\n",
        "a = { b = 1, }\n",
        "a = \n",
        "a = \"open\n",
        "a = \"\"\"open\n",
        "a = [1, 2\n",
        "a = [1 2]\n",
        "a = foo\n",
        "a = 1 b = 2\n",
        "[a\n",
        "[a]]\n",
        "\"\"\"k\"\"\" = 1\n",
        "[\"bad\\q\"]\n",
        "a = 1\n\u{7f}",
    ] {
        unsupported(text.as_bytes());
    }
    let deep = format!("a = {}{}\n", "[".repeat(40), "]".repeat(40));
    unsupported(deep.as_bytes());
    let ok = format!("a = {}{}\n", "[".repeat(5), "]".repeat(5));
    assert!(scan(ok.as_bytes()).is_ok());
}

#[test]
fn fails_closed_on_bad_bytes() {
    unsupported(b"\xEF\xBB\xBFa = 1\n");
    unsupported(b"a = 1\n\xFF\n");
    unsupported(b"a = 1\0\n");
    unsupported(b"a = 1\rb = 2\n");
    unsupported(b"a = 1\r");
    unsupported(b"# c\x01\n");
    unsupported(b"a = 1\nb = 2\r\n");
    let long = format!("# {}\n", "x".repeat(64 * 1024));
    unsupported(long.as_bytes());
    let fine = format!("# {}\n", "x".repeat(64 * 1024 - 4));
    assert!(scan(fine.as_bytes()).is_ok());
    assert_eq!(
        scan(&vec![b'\n'; MAX_FILE_BYTES + 1]).unwrap_err(),
        TomlError::TooLarge
    );
    assert!(scan(&vec![b'\n'; MAX_FILE_BYTES]).is_ok());
}

#[test]
fn reports_statements_and_line_ending() {
    let scanned = scan(b"# c\n\n[a]\nk = \"\"\"\n[x]\n\"\"\"\n[[b]]").unwrap();
    let kinds: Vec<_> = scanned
        .statements
        .iter()
        .map(|s| (s.start, s.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            (0, StatementKind::Comment),
            (4, StatementKind::Blank),
            (5, StatementKind::Table),
            (9, StatementKind::KeyValue),
            (25, StatementKind::ArrayTable),
        ]
    );
    assert_eq!(scanned.line_ending, LineEnding::Lf);
    assert_eq!(scan(b"a = 1\r\n").unwrap().line_ending, LineEnding::Crlf);
    assert_eq!(scan(b"a = 1").unwrap().line_ending, LineEnding::Lf);
}

#[test]
fn renders_deterministically_with_exact_bytes() {
    let servers = [
        http(
            "beta",
            "https://example.invalid/mcp",
            &[("X-B", "2"), ("Authorization", "Bearer fake")],
        ),
        stdio(
            "alpha",
            "fake-cmd",
            &["--a", "b c"],
            &[("Z", "1"), ("A", "2")],
        ),
        stdio("gamma", "run", &[], &[]),
    ];
    let expected = "[mcp_servers.alpha]\ncommand = \"fake-cmd\"\nargs = [\"--a\", \"b c\"]\n\n\
        [mcp_servers.alpha.env]\n\"A\" = \"2\"\n\"Z\" = \"1\"\n\n\
        [mcp_servers.beta]\nurl = \"https://example.invalid/mcp\"\n\n\
        [mcp_servers.beta.http_headers]\n\"Authorization\" = \"Bearer fake\"\n\"X-B\" = \"2\"\n\n\
        [mcp_servers.gamma]\ncommand = \"run\"\n";
    let lf = block(&servers, LineEnding::Lf);
    assert_eq!(std::str::from_utf8(&lf).unwrap(), expected);
    assert_eq!(lf.capacity(), lf.len());
    let crlf = block(&servers, LineEnding::Crlf);
    assert_eq!(
        std::str::from_utf8(&crlf).unwrap(),
        expected.replace('\n', "\r\n")
    );
    assert_eq!(crlf.capacity(), crlf.len());
    assert!(render_block(&[], LineEnding::Lf).unwrap().is_empty());
    let scanned = scan(&lf).unwrap();
    assert_eq!(
        scanned.names.into_iter().collect::<Vec<_>>(),
        ["alpha", "beta", "gamma"]
    );
}

#[test]
fn escapes_and_reads_back_with_toml_edit() {
    let tricky = "q\"b\\n\n\r\t\u{8}\u{c}\u{0}\u{1}\u{1f}\u{7f}é日本\u{1F600} ' # [x]";
    let key = "k \"1\" \\ é\n";
    let servers = [
        stdio(
            "s1",
            tricky,
            &[tricky, ""],
            &[(key, tricky), ("plain", "v")],
        ),
        http("s2", "https://example.invalid/a?b=\"c\"", &[(key, tricky)]),
    ];
    for ending in [LineEnding::Lf, LineEnding::Crlf] {
        let rendered = block(&servers, ending);
        let text = std::str::from_utf8(&rendered).unwrap();
        for c in ['\0', '\u{1}', '\u{7f}'] {
            assert!(!text.contains(c));
        }
        let doc: DocumentMut = text.parse().unwrap();
        let s1 = &doc["mcp_servers"]["s1"];
        assert_eq!(s1["command"].as_str(), Some(tricky));
        let args: Vec<_> = s1["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(args, [tricky, ""]);
        assert_eq!(s1["env"][key].as_str(), Some(tricky));
        assert_eq!(s1["env"]["plain"].as_str(), Some("v"));
        let s2 = &doc["mcp_servers"]["s2"];
        assert_eq!(
            s2["url"].as_str(),
            Some("https://example.invalid/a?b=\"c\"")
        );
        assert_eq!(s2["http_headers"][key].as_str(), Some(tricky));
        assert_eq!(scan(&rendered).unwrap().names.len(), 2);
    }
}

#[test]
fn render_rejects_bad_names_and_duplicates() {
    for name in ["", "a b", "a.b", "é", "x\"", &"n".repeat(65)] {
        assert_eq!(
            render_block(&[stdio(name, "c", &[], &[])], LineEnding::Lf).unwrap_err(),
            TomlError::InvalidName
        );
    }
    assert!(render_block(&[stdio(&"n".repeat(64), "c", &[], &[])], LineEnding::Lf).is_ok());
    assert_eq!(
        render_block(
            &[stdio("a", "c", &[], &[]), stdio("a", "d", &[], &[])],
            LineEnding::Lf
        )
        .unwrap_err(),
        TomlError::Duplicate
    );
    assert_eq!(
        render_block(
            &[stdio("a", "c", &[], &[("K", "1"), ("K", "2")])],
            LineEnding::Lf
        )
        .unwrap_err(),
        TomlError::Duplicate
    );
    assert_eq!(
        render_block(
            &[http("a", "https://e.invalid", &[("K", "1"), ("K", "2")])],
            LineEnding::Lf
        )
        .unwrap_err(),
        TomlError::Duplicate
    );
}

const LIVES: &[&str] = &[
    "",
    "a = 1",
    "a = 1\n",
    "a = 1\r\n",
    "a = 1\r\nb = 2",
    "# comment",
    "\n",
    "\r\n\r\n",
    "[projects.\"/x\"]\ntrust = \"trusted\"\n",
    "[projects.\"/x\"]\ntrust = \"trusted\"",
    "model = \"fake\"\n[mcp_servers.user]\ncommand = \"u\"\n",
    "s = \"\"\"\nmulti\n\"\"\"",
    "s = '''\nmulti\n'''\n\n\n",
    "[a]\r\nk = [\r\n  1,\r\n]\r\n[b]",
];

fn ending_of(live: &str) -> LineEnding {
    scan(live.as_bytes()).unwrap().line_ending
}

#[test]
fn append_find_remove_round_trips_byte_exactly() {
    let a = [stdio("owned-a", "cmd", &["x"], &[("K", "v")])];
    let b = [http("owned-b", "https://example.invalid/m", &[("H", "1")])];
    for live in LIVES {
        let ending = ending_of(live);
        let live = live.as_bytes();
        let tables_a = block(&a, ending);
        let appended = append_block(live, &tables_a, ending).unwrap();
        let owned = &appended.bytes[appended.block.clone()];
        assert!(owned.ends_with(&tables_a));
        assert_eq!(appended.bytes.capacity(), appended.bytes.len());
        assert_eq!(find_block(&appended.bytes, owned).unwrap(), appended.block);
        assert_eq!(&appended.bytes[..appended.block.start], live);
        let removed = remove_block(&appended.bytes, owned).unwrap();
        assert_eq!(&removed[..], live, "{live:?}");
        // none -> A -> B -> A
        let tables_b = block(&b, ending);
        let with_b = append_block(&removed, &tables_b, ending).unwrap();
        let back = remove_block(&with_b.bytes, &with_b.bytes[with_b.block.clone()]).unwrap();
        assert_eq!(&back[..], live);
        let again = append_block(&back, &tables_a, ending).unwrap();
        assert_eq!(again.bytes[..], appended.bytes[..]);
        let foreign = foreign(&appended.bytes, Some(owned)).unwrap();
        check_result(&appended.bytes, &foreign, &["owned-a"]).unwrap();
        check_result(&removed, &foreign, &[]).unwrap();
        assert_eq!(
            check_result(&removed, &foreign, &["owned-a"]).unwrap_err(),
            TomlError::ResultCheck
        );
    }
}

#[test]
fn separator_rule() {
    let tables = block(&[stdio("a", "c", &[], &[])], LineEnding::Lf);
    let lead = |live: &[u8]| {
        let out = append_block(live, &tables, LineEnding::Lf).unwrap();
        out.bytes[live.len()..out.bytes.len() - tables.len()].to_vec()
    };
    assert_eq!(lead(b""), b"");
    assert_eq!(lead(b"x = 1\n"), b"\n");
    assert_eq!(lead(b"x = 1"), b"\n\n");
    let crlf = block(&[stdio("a", "c", &[], &[])], LineEnding::Crlf);
    let out = append_block(b"x = 1", &crlf, LineEnding::Crlf).unwrap();
    assert_eq!(&out.bytes[5..9], b"\r\n\r\n");
    let empty = append_block(b"x = 1", b"", LineEnding::Lf).unwrap();
    assert_eq!((&empty.bytes[..], empty.block), (&b"x = 1"[..], 5..5));
    assert_eq!(
        append_block(b"", b"x", LineEnding::Lf).err(),
        Some(TomlError::InvalidBlock)
    );
    assert_eq!(
        append_block(b"", b"[a]", LineEnding::Lf).err(),
        Some(TomlError::InvalidBlock)
    );
}

#[test]
fn removal_to_empty_yields_empty_bytes() {
    let tables = block(&[stdio("a", "c", &[], &[])], LineEnding::Lf);
    let out = append_block(b"", &tables, LineEnding::Lf).unwrap();
    assert!(remove_block(&out.bytes, &tables).unwrap().is_empty());
}

#[test]
fn block_inside_a_string_is_not_found() {
    let tables = block(&[stdio("a", "c", &[], &[])], LineEnding::Lf);
    let text = std::str::from_utf8(&tables).unwrap();
    for quote in ["\"\"\"", "'''"] {
        let live = format!("s = {quote}\n{text}{quote}\n");
        assert_eq!(
            find_block(live.as_bytes(), &tables).unwrap_err(),
            TomlError::Drift
        );
        let array = format!("s = [\n{text}]\n");
        // The block is inside an array, so scanning may fail or the block is not at top level.
        assert!(find_block(array.as_bytes(), &tables).is_err());
    }
    // In a string and also appended for real: two raw occurrences are drift.
    let live = format!("s = \"\"\"\n{text}\"\"\"\n");
    let both = append_block(live.as_bytes(), &tables, LineEnding::Lf).unwrap();
    assert_eq!(
        find_block(&both.bytes, &both.bytes[both.block.clone()]).unwrap_err(),
        TomlError::Drift
    );
}

#[test]
fn duplicates_and_edits_are_drift() {
    let tables = block(&[stdio("a", "c", &[], &[])], LineEnding::Lf);
    let one = append_block(b"x = 1\n", &tables, LineEnding::Lf).unwrap();
    let owned = one.bytes[one.block.clone()].to_vec();
    let mut twice = one.bytes.to_vec();
    twice.extend_from_slice(&owned);
    assert!(find_block(&twice, &owned).is_err());
    let mut edited = one.bytes.to_vec();
    let at = edited.len() - 3;
    edited[at] = b'Z';
    assert_eq!(find_block(&edited, &owned).unwrap_err(), TomlError::Drift);
    assert_eq!(
        find_block(b"x = 1\n", &owned).unwrap_err(),
        TomlError::Drift
    );
    assert_eq!(find_block(b"x = 1\n", b"").unwrap_err(), TomlError::Drift);
    assert_eq!(
        find_block(b"x = 1\n", b"\n\n").unwrap_err(),
        TomlError::Drift
    );
}

#[test]
fn only_blanks_comments_and_headers_may_follow_the_block() {
    let tables = block(&[stdio("a", "c", &[], &[])], LineEnding::Lf);
    let base = append_block(b"x = 1\n", &tables, LineEnding::Lf).unwrap();
    let owned = base.bytes[base.block.clone()].to_vec();
    let with = |tail: &str| {
        let mut bytes = base.bytes.to_vec();
        bytes.extend_from_slice(tail.as_bytes());
        bytes
    };
    for tail in [
        "",
        "\n",
        "\n\n# note\n\n[projects.\"/p\"]\ntrust = \"x\"\n",
        "[[arr]]\nk = 1\n",
        "# only a comment\n",
    ] {
        let live = with(tail);
        let range = find_block(&live, &owned).unwrap();
        let removed = remove_block(&live, &owned).unwrap();
        assert_eq!(removed.len(), live.len() - range.len());
        assert!(removed.ends_with(tail.as_bytes()));
    }
    for tail in ["k = 1\n", "\n# c\nk = 1\n", "# c\n\"q\" = 2\n", "k = 1"] {
        assert_eq!(
            find_block(&with(tail), &owned).unwrap_err(),
            TomlError::Drift,
            "{tail:?}"
        );
    }
    // An unterminated tail cannot be scanned at all.
    assert_eq!(
        find_block(&with("k = \"\"\"\n"), &owned).unwrap_err(),
        TomlError::Unsupported
    );
}

#[test]
fn conflicts_ignore_the_owned_block() {
    let tables = block(&[stdio("mine", "c", &[], &[])], LineEnding::Lf);
    let live = b"[mcp_servers.user]\ncommand = \"u\"\n[mcp_servers.other.env]\nK = \"1\"\n";
    let appended = append_block(live, &tables, LineEnding::Lf).unwrap();
    let owned = &appended.bytes[appended.block.clone()];
    let outside = foreign(&appended.bytes, Some(owned)).unwrap();
    assert_eq!(outside.names.iter().collect::<Vec<_>>(), ["other", "user"]);
    assert_eq!(
        conflicts(&outside, &["user", "mine", "other", "user", "new"]),
        ["other", "user"]
    );
    assert!(conflicts(&outside, &["mine", "new"]).is_empty());
    let all = foreign(&appended.bytes, None).unwrap();
    assert_eq!(conflicts(&all, &["mine"]), ["mine"]);
    assert_eq!(foreign(live, Some(owned)).unwrap_err(), TomlError::Drift);
}

#[test]
fn result_check_catches_name_mismatch() {
    let live = b"[mcp_servers.user]\ncommand = \"u\"\n";
    let outside = foreign(live, None).unwrap();
    let tables = block(&[stdio("user", "c", &[], &[])], LineEnding::Lf);
    let out = append_block(live, &tables, LineEnding::Lf).unwrap();
    // A name that exists in the file twice is unsupported before it can be compared.
    assert_eq!(
        check_result(&out.bytes, &outside, &["user"]).unwrap_err(),
        TomlError::Unsupported
    );
    assert_eq!(
        check_result(live, &outside, &["user"]).unwrap_err(),
        TomlError::ResultCheck
    );
    check_result(live, &outside, &[]).unwrap();
    assert_eq!(
        check_result(live, &outside, &["user"]).unwrap_err(),
        TomlError::ResultCheck
    );
}

#[test]
fn removal_never_joins_foreign_lines() {
    let a = [stdio("a", "c", &[], &[])];
    for ending in [LineEnding::Lf, LineEnding::Crlf] {
        let eol = std::str::from_utf8(ending.bytes()).unwrap();
        let tables = block(&a, ending);
        let appended = append_block(format!("# note{eol}").as_bytes(), &tables, ending).unwrap();
        let owned = appended.bytes[appended.block.clone()].to_vec();
        // The user deletes the empty line and adds a table after the block.
        let live = format!(
            "# note{eol}[mcp_servers.a]{eol}command = \"c\"{eol}[profiles.work]{eol}model = \"o3\"{eol}"
        );
        assert_eq!(
            find_block(live.as_bytes(), &owned).unwrap_err(),
            TomlError::Drift
        );
        assert_eq!(
            remove_block(live.as_bytes(), &owned).unwrap_err(),
            TomlError::Drift
        );
        // No final line break: the block sits at the end of the file only.
        let appended = append_block(b"# note", &block(&a, ending), ending).unwrap();
        let owned = appended.bytes[appended.block.clone()].to_vec();
        let mut live = appended.bytes.to_vec();
        live.extend_from_slice(format!("[profiles.work]{eol}model = \"o3\"{eol}").as_bytes());
        assert_eq!(find_block(&live, &owned).unwrap_err(), TomlError::Drift);
        let mut live = appended.bytes.to_vec();
        live.extend_from_slice(format!("# tail{eol}").as_bytes());
        assert_eq!(find_block(&live, &owned).unwrap_err(), TomlError::Drift);
        assert_eq!(
            &remove_block(&appended.bytes, &owned).unwrap()[..],
            b"# note"
        );
    }
}

#[test]
fn four_file_forms_round_trip_in_both_directions() {
    let a = [stdio("a", "c", &["1"], &[])];
    let b = [http("b", "https://example.invalid", &[])];
    for (live, ending) in [
        ("x = 1\n", LineEnding::Lf),
        ("x = 1", LineEnding::Lf),
        ("x = 1\r\n", LineEnding::Crlf),
        ("x = 1\r\ny = 2", LineEnding::Crlf),
    ] {
        let (ta, tb) = (block(&a, ending), block(&b, ending));
        let with_a = append_block(live.as_bytes(), &ta, ending).unwrap();
        let owned_a = with_a.bytes[with_a.block.clone()].to_vec();
        let none = remove_block(&with_a.bytes, &owned_a).unwrap();
        assert_eq!(&none[..], live.as_bytes());
        let with_b = append_block(&none, &tb, ending).unwrap();
        let owned_b = with_b.bytes[with_b.block.clone()].to_vec();
        let back = remove_block(&with_b.bytes, &owned_b).unwrap();
        assert_eq!(
            append_block(&back, &ta, ending).unwrap().bytes[..],
            with_a.bytes[..]
        );
    }
}

#[test]
fn dotted_keys_of_one_server_in_the_table_are_one_definition() {
    assert_eq!(
        names("[mcp_servers]\nx.command = \"a\"\ny.command = \"b\"\nx.args = [\"b\"]\nx.env.K = \"v\"\n"),
        ["x", "y"]
    );
    for text in [
        "[mcp_servers]\nx = {}\nx.command = \"a\"\n",
        "[mcp_servers]\nx.command = \"a\"\nx = {}\n",
        "[mcp_servers]\nx.command = \"a\"\n[mcp_servers.x]\n",
        "[mcp_servers.x]\n[mcp_servers]\nx.command = \"a\"\n",
        "[mcp_servers]\nx.command = \"a\"\n[mcp_servers]\nx.args = []\n",
    ] {
        unsupported(text.as_bytes());
    }
}

#[test]
fn search_is_linear_on_adversarial_input() {
    let live = vec![b'\n'; MAX_FILE_BYTES];
    let mut needle = vec![b'\n'; 4000];
    needle.extend_from_slice(b"[x]\n");
    let start = std::time::Instant::now();
    assert_eq!(find_block(&live, &needle).unwrap_err(), TomlError::Drift);
    assert!(start.elapsed().as_secs() < 5);
}
