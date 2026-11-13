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

pub(crate) fn contains_secret(bytes: &[u8]) -> bool {
    private_key(bytes)
        || PREFIXES
            .iter()
            .any(|(prefix, body)| token(bytes, prefix.as_bytes(), *body))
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
