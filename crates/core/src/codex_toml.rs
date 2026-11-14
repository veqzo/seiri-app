//! Pure core of the Codex `config.toml` adapter ([ADR 0031]). Seiri appends one owned text
//! block and later removes exactly its bytes. It never runs a TOML parser on live bytes: a
//! bounded scanner reads names only, and every result is checked by that scanner again.
//! Nothing here touches a file.
//!
//! [ADR 0031]: ../../../docs/adr/0031-codex-adapter-contract.md
use std::{collections::BTreeSet, fmt, ops::Range};
use zeroize::Zeroizing;

mod render;
mod scan;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_differential;

pub use scan::{Scan, Statement, StatementKind};

/// File limit of ADR 0030.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
pub type Secret = Zeroizing<String>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TomlError {
    /// The file is above the 1 MiB limit.
    TooLarge,
    /// "Unsupported layout": the scanner cannot classify the bytes. It never quotes them.
    Unsupported,
    /// The owned block is not found, or the file changed around it.
    Drift,
    /// A server name does not match `[A-Za-z0-9_-]{1,64}`.
    InvalidName,
    /// A duplicate server name, `env` key or header key.
    Duplicate,
    /// The block is not a run of tables that ends with a line end.
    InvalidBlock,
    /// The scanner disagrees with the expected server names of a result.
    ResultCheck,
}
impl fmt::Display for TomlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "The Codex config file is larger than 1 MiB.",
            Self::Unsupported => "The Codex config file uses an unsupported layout.",
            Self::Drift => "The Seiri-owned block of the Codex config file changed outside Seiri.",
            Self::InvalidName => "An MCP server name is not allowed for the Codex config file.",
            Self::Duplicate => "An MCP server name or key is used twice.",
            Self::InvalidBlock => "The generated Codex block is not valid.",
            Self::ResultCheck => "The Codex config result does not match the expected servers.",
        })
    }
}
impl std::error::Error for TomlError {}

/// Line end of a file. A file without line ends counts as LF; mixed line ends are unsupported.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineEnding {
    Lf,
    Crlf,
}
impl LineEnding {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Lf => b"\n",
            Self::Crlf => b"\r\n",
        }
    }
}

/// Neutral description of one server. Values stay in zeroized buffers.
pub struct ServerSpec {
    pub name: String,
    pub transport: ServerTransport,
}
pub enum ServerTransport {
    Stdio {
        command: Secret,
        args: Vec<Secret>,
        env: Vec<(Secret, Secret)>,
    },
    Http {
        url: Secret,
        headers: Vec<(Secret, Secret)>,
    },
}

/// `[A-Za-z0-9_-]{1,64}`
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

/// Scan live bytes: server names below the top-level `mcp_servers`, top-level statements,
/// line ending. Errors never carry content.
pub fn scan(live: &[u8]) -> Result<Scan, TomlError> {
    scan::scan(live)
}

/// Render the servers sorted by name, with the line ending of the target file. Empty input
/// renders no bytes. The result is built in one zeroized buffer of exact capacity.
pub fn render_block(
    servers: &[ServerSpec],
    ending: LineEnding,
) -> Result<Zeroizing<Vec<u8>>, TomlError> {
    render::render(servers, ending)
}

/// The file after an append, and where the owned block sits in it.
pub struct Appended {
    pub bytes: Zeroizing<Vec<u8>>,
    /// Separator bytes plus tables. Store these bytes to find the block later. Empty when the
    /// block was empty.
    pub block: Range<usize>,
}

/// Append `tables` (output of [`render_block`]) after the separator of ADR 0031: one line end
/// when the file is not empty and has no final line end, then one empty line when the file is
/// not empty.
pub fn append_block(live: &[u8], tables: &[u8], ending: LineEnding) -> Result<Appended, TomlError> {
    if tables.is_empty() {
        let mut bytes = Zeroizing::new(Vec::with_capacity(live.len()));
        bytes.extend_from_slice(live);
        return Ok(Appended {
            bytes,
            block: live.len()..live.len(),
        });
    }
    if tables.first() != Some(&b'[') || !tables.ends_with(b"\n") {
        return Err(TomlError::InvalidBlock);
    }
    let eol = ending.bytes();
    let lines = if live.is_empty() {
        0
    } else if live.ends_with(b"\n") {
        1
    } else {
        2
    };
    let total = live.len() + lines * eol.len() + tables.len();
    if total > MAX_FILE_BYTES {
        return Err(TomlError::TooLarge);
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(total));
    bytes.extend_from_slice(live);
    let start = bytes.len();
    for _ in 0..lines {
        bytes.extend_from_slice(eol);
    }
    bytes.extend_from_slice(tables);
    Ok(Appended {
        bytes,
        block: start..total,
    })
}

/// Occurrences of `needle` in `haystack` (KMP, linear). Stops after two hits.
fn occurrences(haystack: &[u8], needle: &[u8]) -> (Option<usize>, bool) {
    let mut fail = vec![0usize; needle.len()];
    let mut k = 0;
    for i in 1..needle.len() {
        while k > 0 && needle[i] != needle[k] {
            k = fail[k - 1];
        }
        if needle[i] == needle[k] {
            k += 1;
        }
        fail[i] = k;
    }
    let (mut first, mut k) = (None, 0);
    for (i, &byte) in haystack.iter().enumerate() {
        while k > 0 && byte != needle[k] {
            k = fail[k - 1];
        }
        if byte == needle[k] {
            k += 1;
        }
        if k == needle.len() {
            if first.is_some() {
                return (first, true);
            }
            first = Some(i + 1 - k);
            k = fail[k - 1];
        }
    }
    (first, false)
}

/// Find `block` (separator bytes plus tables) in `live`. Found means: the exact bytes occur
/// exactly once in the raw file; they start at a line start and the first table is a
/// top-level statement; and after them come only blank lines and comments up to the end of
/// the file or a table header. A block that begins with the separator line break (two line
/// ends before the first `[`: the file had no final line break) starts directly after the
/// last foreign statement and is found only when the end of the file follows it. The form is
/// derived from the block bytes. Anything else is [`TomlError::Drift`].
pub fn find_block(live: &[u8], block: &[u8]) -> Result<Range<usize>, TomlError> {
    let lead = block
        .iter()
        .take_while(|c| matches!(c, b'\r' | b'\n'))
        .count();
    if block.len() == lead || live.len() < block.len() {
        return Err(TomlError::Drift);
    }
    let separator_break = block[..lead].iter().filter(|c| **c == b'\n').count() >= 2;
    let scan = scan(live)?;
    let (found, repeated) = occurrences(live, block);
    let start = found.filter(|_| !repeated).ok_or(TomlError::Drift)?;
    let end = start + block.len();
    let statement = |offset: usize| {
        scan.statements
            .binary_search_by_key(&offset, |s| s.start)
            .ok()
    };
    match statement(start + lead) {
        Some(index) if scan.statements[index].kind == StatementKind::Table => {}
        _ => return Err(TomlError::Drift),
    }
    if separator_break {
        if end != live.len() {
            return Err(TomlError::Drift);
        }
    } else if start != 0 && live[start - 1] != b'\n' {
        return Err(TomlError::Drift);
    }
    if end < live.len() {
        let index = statement(end).ok_or(TomlError::Drift)?;
        for next in &scan.statements[index..] {
            match next.kind {
                StatementKind::Blank | StatementKind::Comment => {}
                StatementKind::Table | StatementKind::ArrayTable => break,
                StatementKind::KeyValue => return Err(TomlError::Drift),
            }
        }
    }
    Ok(start..end)
}

/// Delete exactly the bytes of the found block. The statements before and after the block
/// must be the same in the result, so removal never joins foreign lines. The result can be
/// empty; the caller decides whether an absent file is removed.
pub fn remove_block(live: &[u8], block: &[u8]) -> Result<Zeroizing<Vec<u8>>, TomlError> {
    let range = find_block(live, block)?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(live.len() - range.len()));
    bytes.extend_from_slice(&live[..range.start]);
    bytes.extend_from_slice(&live[range.end..]);
    let before = scan(live)?;
    let after = scan(&bytes)?;
    let key = |s: &Statement| (s.start, s.kind);
    let live_before = before.statements.iter().filter(|s| s.start < range.start);
    let live_after = before
        .statements
        .iter()
        .filter(|s| s.start >= range.end)
        .map(|s| (s.start - range.len(), s.kind));
    let res_before = after.statements.iter().filter(|s| s.start < range.start);
    let res_after = after
        .statements
        .iter()
        .filter(|s| s.start >= range.start)
        .map(key);
    if !live_before.map(key).eq(res_before.map(key)) || !live_after.eq(res_after) {
        return Err(TomlError::Drift);
    }
    Ok(bytes)
}

/// Names and line ending of a file without the owned block.
#[derive(Debug)]
pub struct Foreign {
    pub names: BTreeSet<String>,
    pub line_ending: LineEnding,
}

/// Scan `live` with the owned block removed (when given).
pub fn foreign(live: &[u8], owned_block: Option<&[u8]>) -> Result<Foreign, TomlError> {
    let scanned = match owned_block {
        Some(block) => scan(&remove_block(live, block)?)?,
        None => scan(live)?,
    };
    Ok(Foreign {
        names: scanned.names,
        line_ending: scanned.line_ending,
    })
}

/// Selected names that already exist outside the owned block, sorted.
pub fn conflicts(foreign: &Foreign, selected: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = selected
        .iter()
        .filter(|name| foreign.names.contains(**name))
        .map(|name| (*name).to_owned())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Check a result before it is written: it scans, and its server names are exactly the
/// foreign names plus the owned names, each once.
pub fn check_result(result: &[u8], foreign: &Foreign, owned: &[&str]) -> Result<(), TomlError> {
    let scanned = scan(result)?;
    let mut expected = foreign.names.clone();
    for name in owned {
        if !expected.insert((*name).to_owned()) {
            return Err(TomlError::ResultCheck);
        }
    }
    if scanned.names == expected && scanned.line_ending == foreign.line_ending {
        Ok(())
    } else {
        Err(TomlError::ResultCheck)
    }
}
