//! Bounded scanner for the live Codex `config.toml` ([ADR 0031]). It finds the ends of TOML
//! constructs and copies only server names below the top-level `mcp_servers` table. Values,
//! foreign keys and comments are never copied. Everything it cannot classify fails closed.
//!
//! [ADR 0031]: ../../../../docs/adr/0031-codex-adapter-contract.md
use super::{LineEnding, TomlError, MAX_FILE_BYTES};
use std::collections::BTreeSet;

const MAX_DEPTH: usize = 32;
const MAX_LINE_BYTES: usize = 64 * 1024;
const TABLE: &str = "mcp_servers";

/// Kind of a top-level statement line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementKind {
    Blank,
    Comment,
    Table,
    ArrayTable,
    KeyValue,
}

/// A top-level statement. `start` is a line start outside any string, array or inline table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Statement {
    pub start: usize,
    pub kind: StatementKind,
}

/// Result of a scan. It holds server names and offsets only.
#[derive(Debug)]
pub struct Scan {
    pub names: BTreeSet<String>,
    pub statements: Vec<Statement>,
    pub line_ending: LineEnding,
}

type Res<T> = Result<T, TomlError>;
const BAD: TomlError = TomlError::Unsupported;

pub(super) fn scan(live: &[u8]) -> Res<Scan> {
    if live.len() > MAX_FILE_BYTES {
        return Err(TomlError::TooLarge);
    }
    let line_ending = check_bytes(live)?;
    Scanner {
        b: live,
        pos: 0,
        names: BTreeSet::new(),
        defined: BTreeSet::new(),
        dotted: BTreeSet::new(),
        statements: Vec::new(),
    }
    .run(line_ending)
}

/// UTF-8, no BOM, no NUL or other control bytes, no bare CR, bounded lines, one line ending.
fn check_bytes(b: &[u8]) -> Res<LineEnding> {
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) || std::str::from_utf8(b).is_err() {
        return Err(BAD);
    }
    let (mut lf, mut crlf, mut line) = (0usize, 0usize, 0usize);
    for (i, &byte) in b.iter().enumerate() {
        line += 1;
        match byte {
            b'\n' => {
                if i > 0 && b[i - 1] == b'\r' {
                    crlf += 1;
                } else {
                    lf += 1;
                }
                line = 0;
            }
            b'\r' => {
                if b.get(i + 1) != Some(&b'\n') {
                    return Err(BAD);
                }
            }
            b'\t' => {}
            0..=0x1f | 0x7f => return Err(BAD),
            _ => {}
        }
        if line > MAX_LINE_BYTES {
            return Err(BAD);
        }
    }
    match (lf, crlf) {
        (_, 0) => Ok(LineEnding::Lf),
        (0, _) => Ok(LineEnding::Crlf),
        _ => Err(BAD),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Ctx {
    Root,
    McpRoot,
    Other,
}
#[derive(Clone, Copy)]
struct Part {
    start: usize,
    end: usize,
    basic: bool,
    quoted: bool,
}

struct Scanner<'a> {
    b: &'a [u8],
    pos: usize,
    names: BTreeSet<String>,
    defined: BTreeSet<String>,
    dotted: BTreeSet<String>,
    statements: Vec<Statement>,
}

impl Scanner<'_> {
    fn run(mut self, line_ending: LineEnding) -> Res<Scan> {
        let mut ctx = Ctx::Root;
        while self.pos < self.b.len() {
            let start = self.pos;
            self.ws();
            let kind = match self.peek() {
                Some(b'[') => {
                    let (next, array) = self.header()?;
                    ctx = next;
                    if array {
                        StatementKind::ArrayTable
                    } else {
                        StatementKind::Table
                    }
                }
                Some(b'#') => StatementKind::Comment,
                None | Some(b'\n' | b'\r') => StatementKind::Blank,
                Some(_) => {
                    self.key_value(ctx)?;
                    StatementKind::KeyValue
                }
            };
            self.statements.push(Statement { start, kind });
            self.end_line()?;
        }
        Ok(Scan {
            names: self.names,
            statements: self.statements,
            line_ending,
        })
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }
    fn expect(&mut self, byte: u8) -> Res<()> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(BAD)
        }
    }
    fn eol(&mut self) -> bool {
        match self.peek() {
            Some(b'\n') => self.pos += 1,
            Some(b'\r') => self.pos += 2,
            _ => return false,
        }
        true
    }
    /// Rest of a statement line: spaces, an optional comment, then a line end or the end of file.
    fn end_line(&mut self) -> Res<()> {
        self.ws();
        if self.peek() == Some(b'#') {
            self.comment();
        }
        if self.pos >= self.b.len() || self.eol() {
            Ok(())
        } else {
            Err(BAD)
        }
    }
    /// Stops before the line end; control bytes were rejected up front.
    fn comment(&mut self) {
        while !matches!(self.peek(), None | Some(b'\n' | b'\r')) {
            self.pos += 1;
        }
    }
    fn skip_space_lines(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t') => self.pos += 1,
                Some(b'#') => self.comment(),
                _ if self.eol() => {}
                _ => break,
            }
        }
    }

    fn header(&mut self) -> Res<(Ctx, bool)> {
        let array = self.b.get(self.pos + 1) == Some(&b'[');
        self.pos += 1 + usize::from(array);
        let parts = self.key_parts()?;
        self.ws();
        self.expect(b']')?;
        if array {
            self.expect(b']')?;
        }
        if !self.matches(parts[0], TABLE) {
            return Ok((Ctx::Other, array));
        }
        if array {
            return Err(BAD);
        }
        match parts.get(1) {
            None => {
                self.dotted.clear();
                Ok((Ctx::McpRoot, false))
            }
            Some(&part) => {
                let name = self.name(part)?;
                if parts.len() == 2 {
                    self.define(&name)?;
                }
                self.names.insert(name);
                Ok((Ctx::Other, false))
            }
        }
    }

    fn key_value(&mut self, ctx: Ctx) -> Res<()> {
        let parts = self.key_parts()?;
        self.ws();
        self.expect(b'=')?;
        self.ws();
        match ctx {
            Ctx::Root if self.matches(parts[0], TABLE) => return Err(BAD),
            Ctx::McpRoot => {
                let name = self.name(parts[0])?;
                // Dotted keys with the same first part are one server.
                if parts.len() == 1 || !self.dotted.contains(&name) {
                    self.define(&name)?;
                    if parts.len() > 1 {
                        self.dotted.insert(name.clone());
                    }
                }
                self.names.insert(name);
            }
            _ => {}
        }
        self.value(0)
    }

    /// One explicit definition per server name.
    fn define(&mut self, name: &str) -> Res<()> {
        if self.defined.insert(name.to_owned()) {
            Ok(())
        } else {
            Err(BAD)
        }
    }

    fn key_parts(&mut self) -> Res<Vec<Part>> {
        let mut parts = Vec::new();
        loop {
            self.ws();
            parts.push(self.simple_key()?);
            self.ws();
            if self.peek() == Some(b'.') {
                self.pos += 1;
            } else {
                return Ok(parts);
            }
        }
    }

    fn simple_key(&mut self) -> Res<Part> {
        let start = self.pos;
        match self.peek() {
            Some(quote @ (b'"' | b'\'')) => {
                if self.b[start..].starts_with(&[quote, quote, quote]) {
                    return Err(BAD);
                }
                let end = self.single_line_string(quote)?;
                let part = Part {
                    start: start + 1,
                    end: end - 1,
                    basic: quote == b'"',
                    quoted: true,
                };
                if part.basic && decode(self.slice(part), |_| {}).is_none() {
                    return Err(BAD);
                }
                Ok(part)
            }
            _ => {
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                {
                    self.pos += 1;
                }
                if self.pos == start {
                    return Err(BAD);
                }
                Ok(Part {
                    start,
                    end: self.pos,
                    basic: false,
                    quoted: false,
                })
            }
        }
    }

    fn slice(&self, part: Part) -> &str {
        // Part bounds sit on ASCII quotes or bare-key bytes of a validated UTF-8 buffer.
        std::str::from_utf8(&self.b[part.start..part.end]).unwrap_or("")
    }

    /// Compare a decoded key with `target` without allocating.
    fn matches(&self, part: Part, target: &str) -> bool {
        let text = self.slice(part);
        if !part.quoted || !part.basic {
            return text == target;
        }
        let (mut index, mut equal) = (0usize, true);
        let ok = decode(text, |c| {
            let mut buf = [0u8; 4];
            let bytes = c.encode_utf8(&mut buf).as_bytes();
            if equal && target.as_bytes()[index..].starts_with(bytes) {
                index += bytes.len();
            } else {
                equal = false;
            }
        });
        ok.is_some() && equal && index == target.len()
    }

    /// A server name is the key text; an escape in a quoted name fails closed.
    fn name(&self, part: Part) -> Res<String> {
        let text = self.slice(part);
        if part.basic && text.contains('\\') {
            return Err(BAD);
        }
        Ok(text.to_owned())
    }

    fn value(&mut self, depth: usize) -> Res<()> {
        if depth > MAX_DEPTH {
            return Err(BAD);
        }
        match self.peek() {
            Some(quote @ (b'"' | b'\'')) => {
                if self.b[self.pos..].starts_with(&[quote, quote, quote]) {
                    self.multi_line_string(quote)
                } else {
                    self.single_line_string(quote).map(|_| ())
                }
            }
            Some(b'[') => self.array(depth),
            Some(b'{') => self.inline_table(depth),
            _ => self.scalar(),
        }
    }

    /// Returns the offset after the closing quote.
    fn single_line_string(&mut self, quote: u8) -> Res<usize> {
        self.pos += 1;
        loop {
            match self.peek() {
                None | Some(b'\n' | b'\r') => return Err(BAD),
                Some(c) if c == quote => {
                    self.pos += 1;
                    return Ok(self.pos);
                }
                Some(b'\\') if quote == b'"' => {
                    self.pos += 1;
                    if matches!(self.peek(), None | Some(b'\n' | b'\r')) {
                        return Err(BAD);
                    }
                    self.pos += 1;
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    fn multi_line_string(&mut self, quote: u8) -> Res<()> {
        self.pos += 3;
        loop {
            match self.peek() {
                None => return Err(BAD),
                Some(c) if c == quote => {
                    let mut run = 0;
                    while self.peek() == Some(quote) {
                        run += 1;
                        self.pos += 1;
                    }
                    if run >= 3 {
                        return if run > 5 { Err(BAD) } else { Ok(()) };
                    }
                }
                Some(b'\\') if quote == b'"' => {
                    self.pos += 1;
                    if self.peek().is_none() {
                        return Err(BAD);
                    }
                    self.pos += 1;
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    fn array(&mut self, depth: usize) -> Res<()> {
        self.pos += 1;
        loop {
            self.skip_space_lines();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(());
            }
            self.value(depth + 1)?;
            self.skip_space_lines();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(BAD),
            }
        }
    }

    /// Single line, no trailing comma.
    fn inline_table(&mut self, depth: usize) -> Res<()> {
        self.pos += 1;
        self.ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.key_parts()?;
            self.expect(b'=')?;
            self.ws();
            self.value(depth + 1)?;
            self.ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(BAD),
            }
        }
    }

    fn scalar(&mut self) -> Res<()> {
        let start = self.pos;
        let allowed =
            |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.' | b'_' | b':');
        while self.peek().is_some_and(allowed) {
            self.pos += 1;
        }
        // A local date-time may use a space between date and time.
        if self.pos - start == 10
            && self.b[start + 4] == b'-'
            && self.peek() == Some(b' ')
            && self.b.get(self.pos + 1).is_some_and(u8::is_ascii_digit)
        {
            self.pos += 1;
            while self.peek().is_some_and(allowed) {
                self.pos += 1;
            }
        }
        let token = &self.b[start..self.pos];
        let numeric =
            matches!(token.first(), Some(c) if c.is_ascii_digit() || *c == b'+' || *c == b'-');
        if token.is_empty() || !(numeric || matches!(token, b"true" | b"false" | b"inf" | b"nan")) {
            return Err(BAD);
        }
        Ok(())
    }
}

/// Decode TOML basic-string escapes, passing each char to `sink`. `None` on an invalid escape.
fn decode(text: &str, mut sink: impl FnMut(char)) -> Option<()> {
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            sink(c);
            continue;
        }
        let decoded = match chars.next()? {
            'b' => '\u{8}',
            't' => '\t',
            'n' => '\n',
            'f' => '\u{c}',
            'r' => '\r',
            'e' => '\u{1b}',
            '"' => '"',
            '\\' => '\\',
            'x' => hex(&mut chars, 2)?,
            'u' => hex(&mut chars, 4)?,
            'U' => hex(&mut chars, 8)?,
            _ => return None,
        };
        sink(decoded);
    }
    Some(())
}

fn hex(chars: &mut std::str::Chars<'_>, digits: usize) -> Option<char> {
    let mut value = 0u32;
    for _ in 0..digits {
        value = value
            .checked_mul(16)?
            .checked_add(chars.next()?.to_digit(16)?)?;
    }
    char::from_u32(value)
}
