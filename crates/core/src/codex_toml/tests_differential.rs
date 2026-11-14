//! Differential corpus against `toml_edit` on generated documents with fake values and a fixed
//! seed. The scanner must return the same top-level `mcp_servers` names or block; it must never
//! return a different set.
use super::*;
use toml_edit::{DocumentMut, Item};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const SCALARS: &[&str] = &[
    "1",
    "-5",
    "3.14",
    "true",
    "inf",
    "1979-05-27",
    "1979-05-27T07:32:00Z",
    "1979-05-27 07:32:00",
    "07:32:00",
    "\"plain\"",
    "'lit'",
    "\"esc \\\" \\\\ \\u0041 [mcp_servers.fake]\"",
    "\"\"\"\nml [mcp_servers.fake]\n[mcp_servers.fake2.env]\n\"\"\"",
    "'''\nraw [mcp_servers.fake3]\n\\n'''",
    "\"\"\"say \"hi\"\"\"\"",
    "\"\"\"\\\n   folded\"\"\"",
    "[1, 2, 3]",
    "[\n  \"a\", # c ]\n  \"[mcp_servers.x]\",\n]",
    "{ a = 1, b = \"x\" }",
    "{ a = { b = [1, 2] } }",
];
const NAMES: &[&str] = &["alpha", "beta", "gamma", "d-e_f", "x1", "Zed"];

fn noise(rng: &mut Rng, n: &mut usize, out: &mut String) {
    for _ in 0..rng.below(4) {
        *n += 1;
        match rng.below(5) {
            0 => out.push_str(&format!("k{n} = {}\n", rng.pick(SCALARS))),
            1 => out.push_str("# [mcp_servers.fake] \"\"\"\n"),
            2 => out.push('\n'),
            3 => out.push_str(&format!("\"quoted key {n}\" = {}\n", rng.pick(SCALARS))),
            _ => out.push_str(&format!("d{n}.e = {}   # trailing\n", rng.pick(SCALARS))),
        }
    }
}

/// Returns the document and whether it uses a layout that the scanner must block.
fn generate(rng: &mut Rng) -> (String, bool) {
    let mut n = 0;
    let mut out = String::new();
    let mut blocked = false;
    match rng.below(8) {
        0 => {
            out.push_str("mcp_servers.alpha.command = \"a\"\n");
            blocked = true;
        }
        1 => {
            out.push_str("mcp_servers = { alpha = { command = \"a\" } }\n");
            blocked = true;
        }
        _ => {}
    }
    noise(rng, &mut n, &mut out);
    let mut sections: Vec<String> = Vec::new();
    if !blocked {
        let mut rest: Vec<&str> = NAMES.to_vec();
        if rng.below(4) == 0 {
            let mut table = String::from("[mcp_servers]\n");
            table.push_str(&format!(
                "{} = {{ command = \"a\", args = [\"1\"] }}\n",
                rest.remove(0)
            ));
            let dotted = rest.remove(0);
            table.push_str(&format!("\"{dotted}\".command = \"b\"\n"));
            table.push_str(&format!("{dotted}.args = [\"1\"]\n"));
            table.push_str(&format!("{dotted}.env.K = \"v\"\n"));
            sections.push(table);
        }
        for name in rest {
            if rng.below(4) == 0 {
                continue;
            }
            let mut table = match rng.below(4) {
                0 => format!("[mcp_servers.{name}]\ncommand = \"c\"\nargs = [\"x\"]\n"),
                1 => format!("[ mcp_servers . \"{name}\" ]\ncommand = \"c\"\n"),
                2 => format!("[mcp_servers.'{name}'] # c\nurl = \"https://example.invalid\"\n"),
                _ => format!("[mcp_servers.{name}.env]\nK = \"v\"\n"),
            };
            if rng.below(2) == 0 && !table.contains(".env]") {
                table.push_str(&format!("\n[mcp_servers.{name}.env]\nK = \"v\"\n"));
            }
            sections.push(table);
        }
    }
    for _ in 0..rng.below(4) {
        n += 1;
        let header = match rng.below(4) {
            0 => format!("[projects.\"/home/u/p{n}\"]"),
            1 => format!("[profiles.p{n}.mcp_servers.z{n}]"),
            2 => format!("[tui{n}]"),
            _ => format!("[[arr{n}]]"),
        };
        let mut body = format!("{header}\n");
        noise(rng, &mut n, &mut body);
        sections.push(body);
    }
    // Fisher-Yates over sections; the `[mcp_servers]` table stays a regular section.
    for i in (1..sections.len()).rev() {
        let j = rng.below(i + 1);
        sections.swap(i, j);
    }
    for mut section in sections {
        // Noise inside a table never breaks it: keys are unique per counter.
        noise(rng, &mut n, &mut section);
        out.push_str(&section);
    }
    if rng.below(3) == 0 {
        while out.ends_with('\n') {
            out.pop();
        }
    }
    if rng.below(3) == 0 {
        out = out.replace('\n', "\r\n");
    }
    (out, blocked)
}

fn expected(text: &str) -> Option<Vec<String>> {
    let doc: DocumentMut = text.parse().ok()?;
    Some(match doc.get("mcp_servers").and_then(Item::as_table_like) {
        Some(table) => {
            let mut keys: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
            keys.sort();
            keys
        }
        None => Vec::new(),
    })
}

fn compare(text: &str, stats: &mut [usize; 3]) {
    let Some(names) = expected(text) else {
        stats[2] += 1;
        return;
    };
    match scan(text.as_bytes()) {
        Ok(scanned) => {
            assert_eq!(
                scanned.names.into_iter().collect::<Vec<_>>(),
                names,
                "{text:?}"
            );
            stats[0] += 1;
        }
        Err(TomlError::Unsupported) => stats[1] += 1,
        Err(other) => panic!("unexpected {other:?}"),
    }
}

#[test]
fn generated_documents_match_toml_edit() {
    let mut rng = Rng(0x5E15_E1A5_u64 ^ 0x9E37_79B9_7F4A_7C15);
    let mut stats = [0usize; 3];
    for _ in 0..1500 {
        let (text, blocked) = generate(&mut rng);
        let before = stats[0];
        compare(&text, &mut stats);
        if !blocked && expected(&text).is_some() {
            assert_eq!(
                stats[0],
                before + 1,
                "scanner blocked a supported layout: {text:?}"
            );
        }
    }
    assert!(stats[0] > 1000, "{stats:?}");
}

#[test]
fn mutated_documents_never_yield_a_wrong_set() {
    const EDITS: &[&str] = &[
        "[",
        "]",
        "\"",
        "'",
        "\"\"\"",
        "'''",
        "#",
        "{",
        "}",
        ".",
        "=",
        ",",
        "\n",
        "\r",
        "\\",
        " ",
        "mcp_servers",
        "x",
    ];
    let mut rng = Rng(0xC0DE_C0DE_1234_5678);
    let mut stats = [0usize; 3];
    for _ in 0..600 {
        let (text, _) = generate(&mut rng);
        for _ in 0..6 {
            let mut chars: Vec<char> = text.chars().collect();
            if chars.is_empty() {
                continue;
            }
            let at = rng.below(chars.len());
            let edit = rng.pick(EDITS);
            match rng.below(3) {
                0 => {
                    chars.remove(at);
                }
                1 => {
                    chars.splice(at..at, edit.chars());
                }
                _ => {
                    chars.splice(at..=at, edit.chars());
                }
            }
            compare(&chars.into_iter().collect::<String>(), &mut stats);
        }
    }
    assert!(stats[0] > 500 && stats[1] > 50, "{stats:?}");
}

#[test]
fn generated_documents_round_trip_with_exact_bytes() {
    let tables_for = |ending| {
        render_block(
            &[ServerSpec {
                name: "owned".into(),
                transport: ServerTransport::Stdio {
                    command: Zeroizing::new("cmd".into()),
                    args: vec![Zeroizing::new("a\"b".into())],
                    env: vec![(Zeroizing::new("K".into()), Zeroizing::new("v".into()))],
                },
            }],
            ending,
        )
        .unwrap()
    };
    let mut rng = Rng(0xABCD_EF01_2345_6789);
    let mut round_trips = 0;
    for _ in 0..800 {
        let (text, _) = generate(&mut rng);
        let Ok(scanned) = scan(text.as_bytes()) else {
            continue;
        };
        let tables = tables_for(scanned.line_ending);
        let live = text.as_bytes();
        let appended = append_block(live, &tables, scanned.line_ending).unwrap();
        let owned = appended.bytes[appended.block.clone()].to_vec();
        let outside = foreign(&appended.bytes, Some(&owned)).unwrap();
        assert_eq!(outside.names, scanned.names);
        check_result(&appended.bytes, &outside, &["owned"]).unwrap();
        let removed = remove_block(&appended.bytes, &owned).unwrap();
        assert_eq!(&removed[..], live, "{text:?}");
        round_trips += 1;
    }
    assert!(round_trips > 500);
}
