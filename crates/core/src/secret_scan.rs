//! T10 check for content that Seiri copies into a project work tree ([ADR 0027]).
//! It answers only whether a match exists; it never returns or logs the match.

/// Known token prefixes and the minimum length of the token body after them.
const PREFIXES: [(&str, usize); 9] = [
    ("AKIA", 16),
    ("sk-", 20),
    ("ghp_", 30),
    ("gho_", 30),
    ("ghu_", 30),
    ("ghs_", 30),
    ("github_pat_", 22),
    ("xoxb-", 10),
    ("xoxp-", 10),
];

/// Scans the raw bytes and, for text with a UTF-16 byte order mark, the decoded text.
/// Base64 or split tokens are out of scope ([THREAT_MODEL.md] T10).
pub(crate) fn contains_secret(bytes: &[u8]) -> bool {
    matches(bytes) || utf16(bytes).is_some_and(|text| matches(text.as_bytes()))
}

fn matches(bytes: &[u8]) -> bool {
    private_key(bytes)
        || PREFIXES
            .iter()
            .any(|(prefix, body)| token(bytes, prefix.as_bytes(), *body))
}

fn utf16(bytes: &[u8]) -> Option<String> {
    let little = match bytes.get(..2)? {
        [0xFF, 0xFE] => true,
        [0xFE, 0xFF] => false,
        _ => return None,
    };
    let units = bytes[2..].chunks_exact(2).map(|pair| {
        let pair = [pair[0], pair[1]];
        if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    Some(
        char::decode_utf16(units)
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

fn private_key(bytes: &[u8]) -> bool {
    positions(bytes, b"-----BEGIN ").any(|at| {
        let line = &bytes[at..];
        let line = &line[..line.iter().position(|&b| b == b'\n').unwrap_or(line.len())];
        find(line, b"PRIVATE KEY-----").is_some()
    })
}

/// A prefix at a word start, followed by at least `body` token characters.
fn token(bytes: &[u8], prefix: &[u8], body: usize) -> bool {
    let aws = prefix == b"AKIA";
    positions(bytes, prefix).any(|at| {
        let boundary = at == 0 || !word(bytes[at - 1]);
        let length = bytes[at + prefix.len()..]
            .iter()
            .take_while(|&&b| {
                if aws {
                    b.is_ascii_uppercase() || b.is_ascii_digit()
                } else {
                    word(b)
                }
            })
            .count();
        boundary && length >= body
    })
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn positions<'a>(haystack: &'a [u8], needle: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    let mut start = 0;
    std::iter::from_fn(move || {
        let at = start + find(haystack.get(start..)?, needle)?;
        start = at + 1;
        Some(at)
    })
}

#[cfg(test)]
mod tests {
    use super::contains_secret;

    // Synthetic values built at run time, so the source holds no token-shaped literal.
    fn fake(prefix: &str, length: usize) -> String {
        format!(
            "{prefix}{}",
            "a1B2"
                .repeat(length)
                .chars()
                .take(length)
                .collect::<String>()
        )
    }

    #[test]
    fn known_prefixes_and_private_keys_match() {
        for (prefix, length) in [
            ("sk-", 40),
            ("ghp_", 36),
            ("github_pat_", 40),
            ("xoxb-", 24),
        ] {
            let text = format!("key: \"{}\"\n", fake(prefix, length));
            assert!(contains_secret(text.as_bytes()), "{prefix}");
        }
        let aws = format!("id={}{}", "AKIA", "ABCDEFGHIJKLMNOP");
        assert!(contains_secret(aws.as_bytes()));
        let key = format!("-----BEGIN OPENSSH {}-----\nabc\n", "PRIVATE KEY");
        assert!(contains_secret(key.as_bytes()));
    }

    #[test]
    fn utf16_text_with_a_byte_order_mark_is_decoded() {
        let text = format!("key = {}", fake("ghp_", 36));
        let mut little = vec![0xFF, 0xFE];
        let mut big = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            little.extend(unit.to_le_bytes());
            big.extend(unit.to_be_bytes());
        }
        assert!(contains_secret(&little) && contains_secret(&big));
        let plain: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("plain notes".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert!(!contains_secret(&plain));
    }

    #[test]
    fn ordinary_text_does_not_match() {
        for text in [
            "Run the risk-assessment-checklist-for-releases skill.",
            "Use sk-learn for models.",
            "ghp_ tokens start with this prefix.",
            "-----BEGIN PUBLIC KEY-----",
            "AKIA",
            "",
        ] {
            assert!(!contains_secret(text.as_bytes()), "{text}");
        }
        let embedded = format!("task{}", fake("sk-", 40));
        assert!(!contains_secret(embedded.as_bytes()));
    }
}
