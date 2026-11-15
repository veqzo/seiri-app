//! Pure rendering of agent-specific instruction sections (ADR 0033).

use crate::profiles::AgentId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderError {
    InvalidUtf8,
    BareCarriageReturn,
    InvalidMarker,
    NestedSection,
    UnmatchedClose,
    UnclosedSection,
}

/// Render the selected agent's sections while preserving all retained source bytes.
/// The entire document is validated, including sections for other agents.
pub fn render(source: &[u8], target: AgentId) -> Result<Vec<u8>, RenderError> {
    std::str::from_utf8(source).map_err(|_| RenderError::InvalidUtf8)?;
    if source
        .iter()
        .enumerate()
        .any(|(i, &byte)| byte == b'\r' && source.get(i + 1) != Some(&b'\n'))
    {
        return Err(RenderError::BareCarriageReturn);
    }

    let mut output = Vec::with_capacity(source.len());
    let mut section = None;
    for line in source.split_inclusive(|&byte| byte == b'\n') {
        let content = line.strip_suffix(b"\n").unwrap_or(line);
        let content = content.strip_suffix(b"\r").unwrap_or(content);
        let opening = match content {
            b"<!-- seiri:agent=claude -->" => Some(AgentId::Claude),
            b"<!-- seiri:agent=codex -->" => Some(AgentId::Codex),
            b"<!-- seiri:agent=antigravity -->" => Some(AgentId::Antigravity),
            _ => None,
        };
        if let Some(agent) = opening {
            if section.is_some() {
                return Err(RenderError::NestedSection);
            }
            section = Some(agent);
        } else if content == b"<!-- /seiri -->" {
            if section.take().is_none() {
                return Err(RenderError::UnmatchedClose);
            }
        } else if has_reserved_prefix(content) {
            return Err(RenderError::InvalidMarker);
        } else if section.is_none() || section == Some(target) {
            output.extend_from_slice(line);
        }
    }
    if section.is_some() {
        return Err(RenderError::UnclosedSection);
    }
    Ok(output)
}

fn has_reserved_prefix(line: &[u8]) -> bool {
    line.windows(4).enumerate().any(|(index, bytes)| {
        if bytes != b"<!--" {
            return false;
        }
        let mut rest = trim_horizontal(&line[index + 4..]);
        if let Some(after_slash) = rest.strip_prefix(b"/") {
            rest = trim_horizontal(after_slash);
            return rest.strip_prefix(b"seiri").is_some_and(|suffix| {
                suffix
                    .first()
                    .is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_')
            });
        }
        rest.strip_prefix(b"seiri")
            .is_some_and(|suffix| trim_horizontal(suffix).starts_with(b":"))
    })
}

/// Foreign instruction files with marker-like content must not be replaced.
/// Invalid UTF-8 is also blocked rather than interpreting lossy text.
pub(crate) fn contains_reserved_marker(source: &[u8]) -> bool {
    std::str::from_utf8(source).is_err()
        || source.split(|&byte| byte == b'\n').any(has_reserved_prefix)
}

fn trim_horizontal(mut input: &[u8]) -> &[u8] {
    while matches!(input.first(), Some(b' ' | b'\t')) {
        input = &input[1..];
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENTS: [AgentId; 3] = [AgentId::Claude, AgentId::Codex, AgentId::Antigravity];

    #[test]
    fn renders_repeated_sections_and_preserves_selected_bytes() {
        let source = "α\r\n<!-- seiri:agent=claude -->\nC\r\n<!-- /seiri -->\r\n<!-- seiri:agent=codex -->\r\nX\n<!-- /seiri -->\n<!-- seiri:agent=antigravity -->\n<!-- /seiri -->\n<!-- seiri:agent=claude -->\n終\n<!-- /seiri -->\nlast".as_bytes();
        for (agent, expected) in [
            (AgentId::Claude, "α\r\nC\r\n終\nlast"),
            (AgentId::Codex, "α\r\nX\nlast"),
            (AgentId::Antigravity, "α\r\nlast"),
        ] {
            assert_eq!(render(source, agent).unwrap(), expected.as_bytes());
        }
    }

    #[test]
    fn plain_text_and_marker_at_eof() {
        let source = "é\r\ntext\nno newline".as_bytes();
        for agent in AGENTS {
            assert_eq!(render(source, agent).unwrap(), source);
            assert_eq!(
                render(b"<!-- seiri:agent=codex -->\nbody\n<!-- /seiri -->", agent).unwrap(),
                if agent == AgentId::Codex {
                    b"body\n".as_slice()
                } else {
                    b"".as_slice()
                }
            );
        }
    }

    #[test]
    fn rejects_bad_sources_for_every_target() {
        let cases: &[(&[u8], RenderError)] = &[
            (b"\xff", RenderError::InvalidUtf8),
            (b"a\rb", RenderError::BareCarriageReturn),
            (b"<!-- /seiri -->", RenderError::UnmatchedClose),
            (b"<!-- seiri:agent=claude -->", RenderError::UnclosedSection),
            (b"<!-- seiri:agent=claude -->\n<!-- seiri:agent=codex -->\n", RenderError::NestedSection),
            (b"<!-- seiri:agent=other -->", RenderError::InvalidMarker),
            (b"<!--seiri:agent=codex -->", RenderError::InvalidMarker),
            (b"<!-- seiri :agent=codex -->", RenderError::InvalidMarker),
            (b"prefix <!--\tseiri\t:agent=codex -->", RenderError::InvalidMarker),
            (b"<!-- / seiri -->", RenderError::InvalidMarker),
            (b"<!--\t/\tseiri\t-->", RenderError::InvalidMarker),
            (b"```\n<!--seiri:agent=codex -->\n```", RenderError::InvalidMarker),
            (b"<!-- seiri:agent=claude -->\nignored\n<!-- /seiri -->\n<!-- seiri:agent=other -->", RenderError::InvalidMarker),
        ];
        for (source, expected) in cases {
            for agent in AGENTS {
                assert_eq!(render(source, agent), Err(*expected), "{source:?}");
            }
        }
    }

    #[test]
    fn does_not_infer_other_comments_as_markers() {
        let source = b"<!-- seirix: prose -->\n<!-- /seiri_extra -->\n<!-- /seiris -->\n<!-- Seiri:agent=codex -->";
        assert_eq!(render(source, AgentId::Codex).unwrap(), source);
    }
}
