//! Per-server splice of `mcpServers` in `~/.claude.json` ([ADR 0026]), at the top level
//! or inside an existing `projects.<key>` member ([ADR 0027]). Pure functions over
//! zeroized buffers. Values never enter `serde_json::Value`, and every byte outside the
//! changed members stays the same.
use crate::settings_overlay::{end_string, end_value, skip_space};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use zeroize::Zeroizing;

pub(crate) type Bytes = Zeroizing<Vec<u8>>;
const KEY: &str = "mcpServers";

/// `~/.claude.json` is not a strict JSON object with an object `mcpServers`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileError;

struct Member {
    key: String,
    start: usize,
    value: Range<usize>,
}
struct Object {
    open: usize,
    close: usize,
    members: Vec<Member>,
}
/// Where the `mcpServers` object lives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Scope<'a> {
    /// The top-level `mcpServers` member.
    Global,
    /// `mcpServers` inside the one `projects` member whose decoded key matches `key`.
    Project { key: &'a str, fold: bool },
}
impl<'a> Scope<'a> {
    /// A project scope with the key matching of this OS.
    pub(crate) fn project(key: &'a str) -> Self {
        Self::Project {
            key,
            fold: cfg!(any(windows, target_os = "macos")),
        }
    }
}

/// Why a scope cannot be edited. Never carries file content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScopeError {
    File,
    /// No file, no `projects` member or no member for the project key.
    Missing,
    Ambiguous,
}
impl From<ScopeError> for FileError {
    fn from(_: ScopeError) -> Self {
        FileError
    }
}

struct Layout {
    /// The object that holds `mcpServers`: the file object or the project member.
    top: Object,
    /// Start of the member that holds `top`; `None` for the file object.
    holder: Option<usize>,
    /// Index of the `mcpServers` member in `top` and its object.
    servers: Option<(usize, Object)>,
}

fn scan(bytes: &[u8], scope: Scope<'_>) -> Result<Layout, FileError> {
    Ok(locate(bytes, scope)?)
}

/// Finds the object that holds `mcpServers`. A duplicate key at any level that it walks
/// (file, `projects`, project member, `mcpServers`) is an error.
fn locate(bytes: &[u8], scope: Scope<'_>) -> Result<Layout, ScopeError> {
    let file_error = |_: FileError| ScopeError::File;
    serde_json::from_slice::<serde::de::IgnoredAny>(bytes).map_err(|_| ScopeError::File)?;
    let open = skip_space(bytes, 0);
    let file = object(bytes, open).map_err(file_error)?;
    let (top, holder) = match scope {
        Scope::Global => (file, None),
        Scope::Project { key, fold } => {
            let projects = file
                .members
                .iter()
                .find(|member| member.key == "projects")
                .ok_or(ScopeError::Missing)?;
            let all = object(bytes, projects.value.start).map_err(file_error)?;
            let mut hits = all
                .members
                .iter()
                .filter(|member| key_matches(&member.key, key, fold));
            let found = hits.next().ok_or(ScopeError::Missing)?;
            if hits.next().is_some() {
                return Err(ScopeError::Ambiguous);
            }
            let top = object(bytes, found.value.start).map_err(file_error)?;
            (top, Some(found.start))
        }
    };
    let servers = match top.members.iter().position(|member| member.key == KEY) {
        Some(index) => Some((
            index,
            object(bytes, top.members[index].value.start).map_err(file_error)?,
        )),
        None => None,
    };
    Ok(Layout {
        top,
        holder,
        servers,
    })
}

/// Claude Code's `projects.<key>` form is verified on Windows only ([ADR 0027]); `os` is
/// a `std::env::consts::OS` value. Every project `mcpConfig` step checks it.
pub(crate) fn project_os_supported(os: &str) -> bool {
    os == "windows"
}

/// A decoded `projects` key equals the canonical key; `fold` ignores ASCII case only,
/// because other characters may be distinct folders (U+212A is not `k` on NTFS).
pub(crate) fn key_matches(decoded: &str, canonical: &str, fold: bool) -> bool {
    if fold {
        decoded.eq_ignore_ascii_case(canonical)
    } else {
        decoded == canonical
    }
}

/// The `projects` key of a canonical project path in Claude Code's form. A Windows
/// drive path gets `/` separators and an upper-case drive letter, with no trailing separator.
pub(crate) fn claude_key(path: &str) -> String {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let mut key = if drive {
        let mut key = path.replace('\\', "/");
        key[..1].make_ascii_uppercase();
        key
    } else {
        path.to_owned()
    };
    while key.len() > if drive { 3 } else { 1 } && key.ends_with('/') {
        key.pop();
    }
    key
}

/// Checks that the project member of `bytes` can be edited. `None` is a missing file.
pub(crate) fn check_project(bytes: Option<&[u8]>, scope: Scope<'_>) -> Result<(), ScopeError> {
    locate(bytes.ok_or(ScopeError::Missing)?, scope).map(|_| ())
}

/// Member spans of the object at `open`. Rejects duplicate keys.
fn object(bytes: &[u8], open: usize) -> Result<Object, FileError> {
    if bytes.get(open) != Some(&b'{') {
        return Err(FileError);
    }
    let mut at = open + 1;
    let mut members = Vec::new();
    let mut seen = BTreeSet::new();
    loop {
        at = skip_space(bytes, at);
        match bytes.get(at) {
            Some(b'}') => break,
            Some(b'"') => {}
            _ => return Err(FileError),
        }
        let start = at;
        at = end_string(bytes, at).map_err(|_| FileError)?;
        let key: String = serde_json::from_slice(&bytes[start..at]).map_err(|_| FileError)?;
        if !seen.insert(key.clone()) {
            return Err(FileError);
        }
        at = skip_space(bytes, at);
        if bytes.get(at) != Some(&b':') {
            return Err(FileError);
        }
        let value_start = skip_space(bytes, at + 1);
        let value_end = end_value(bytes, value_start).map_err(|_| FileError)?;
        members.push(Member {
            key,
            start,
            value: value_start..value_end,
        });
        at = skip_space(bytes, value_end);
        match bytes.get(at) {
            Some(b',') => at += 1,
            Some(b'}') => break,
            _ => return Err(FileError),
        }
    }
    Ok(Object {
        open,
        close: at,
        members,
    })
}

/// Checks that `bytes` is an editable `~/.claude.json`.
pub(crate) fn validate(bytes: &[u8], scope: Scope<'_>) -> Result<(), FileError> {
    scan(bytes, scope).map(|_| ())
}

/// The raw value of server `name`, if present.
pub(crate) fn member<'a>(
    bytes: &'a [u8],
    scope: Scope<'_>,
    name: &str,
) -> Result<Option<&'a [u8]>, FileError> {
    let layout = scan(bytes, scope)?;
    Ok(layout.servers.and_then(|(_, servers)| {
        servers
            .members
            .iter()
            .find(|member| member.key == name)
            .map(|member| &bytes[member.value.clone()])
    }))
}

fn server_names(bytes: &[u8], scope: Scope<'_>) -> Result<Vec<String>, FileError> {
    Ok(scan(bytes, scope)?
        .servers
        .map(|(_, servers)| {
            servers
                .members
                .into_iter()
                .map(|member| member.key)
                .collect()
        })
        .unwrap_or_default())
}

/// Equal JSON text after whitespace outside strings is removed.
pub(crate) fn same_json(left: &[u8], right: &[u8]) -> bool {
    let mut left = Significant::new(left);
    let mut right = Significant::new(right);
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (a, b) if a == b => {}
            _ => return false,
        }
    }
}
fn same(left: Option<&[u8]>, right: Option<&[u8]>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => same_json(left, right),
        _ => false,
    }
}
struct Significant<'a> {
    bytes: &'a [u8],
    at: usize,
    string: bool,
    escape: bool,
}
impl<'a> Significant<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            string: false,
            escape: false,
        }
    }
}
impl Iterator for Significant<'_> {
    type Item = u8;
    fn next(&mut self) -> Option<u8> {
        loop {
            let byte = *self.bytes.get(self.at)?;
            self.at += 1;
            if self.string {
                if self.escape {
                    self.escape = false;
                } else if byte == b'\\' {
                    self.escape = true;
                } else if byte == b'"' {
                    self.string = false;
                }
                return Some(byte);
            }
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                b'"' => self.string = true,
                _ => {}
            }
            return Some(byte);
        }
    }
}

/// Builds `text` with `range` replaced by `parts` in one buffer of exact size.
fn splice(text: &[u8], range: Range<usize>, parts: &[&[u8]]) -> Bytes {
    let size = text.len() - range.len() + parts.iter().map(|part| part.len()).sum::<usize>();
    let mut output = Zeroizing::new(Vec::with_capacity(size));
    output.extend_from_slice(&text[..range.start]);
    for part in parts {
        output.extend_from_slice(part);
    }
    output.extend_from_slice(&text[range.end..]);
    output
}

/// Writes `value` like `JSON.stringify(value, null, 2)` below `indent`. Strings stay verbatim.
fn pretty(value: &[u8], indent: &[u8], unit: &[u8], newline: &[u8], out: &mut dyn FnMut(&[u8])) {
    let mut depth = 0usize;
    let line = |depth: usize, out: &mut dyn FnMut(&[u8])| {
        out(newline);
        out(indent);
        for _ in 0..depth {
            out(unit);
        }
    };
    let mut at = 0;
    while at < value.len() {
        match value[at] {
            b'"' => {
                let end = end_string(value, at).unwrap_or(value.len());
                out(&value[at..end]);
                at = end;
                continue;
            }
            open @ (b'{' | b'[') => {
                let next = skip_space(value, at + 1);
                if matches!(value.get(next), Some(b'}' | b']')) {
                    out(&[open, value[next]]);
                    at = next + 1;
                    continue;
                }
                out(&[open]);
                depth += 1;
                line(depth, out);
            }
            close @ (b'}' | b']') => {
                depth = depth.saturating_sub(1);
                line(depth, out);
                out(&[close]);
            }
            b',' => {
                out(b",");
                line(depth, out);
            }
            b':' => out(b": "),
            b' ' | b'\t' | b'\r' | b'\n' => {}
            byte => out(&[byte]),
        }
        at += 1;
    }
}

/// An edit session over one file. Each step rescans, so spans are never stale.
struct Editor<'a> {
    fixed_indent: bool,
    text: Bytes,
    newline: &'static [u8],
    scope: Scope<'a>,
}
impl<'a> Editor<'a> {
    fn new(text: Bytes, scope: Scope<'a>) -> Self {
        let newline: &'static [u8] = if text.windows(2).any(|pair| pair == b"\r\n") {
            b"\r\n"
        } else {
            b"\n"
        };
        Self {
            fixed_indent: false,
            text,
            newline,
            scope,
        }
    }
    fn layout(&self) -> Result<Layout, FileError> {
        scan(&self.text, self.scope)
    }
    /// Whitespace before `at` on its line, or `None` when other text precedes it
    /// there or no line break precedes it (a single-line layout).
    fn indent(&self, at: usize) -> Option<Vec<u8>> {
        let start = self.text[..at].iter().rposition(|&b| b == b'\n')? + 1;
        let indent = &self.text[start..at];
        indent
            .iter()
            .all(|&b| b == b' ' || b == b'\t')
            .then(|| indent.to_vec())
    }
    fn unit(indent: &[u8]) -> &'static [u8] {
        if indent.contains(&b'\t') {
            b"\t"
        } else {
            b"  "
        }
    }
    fn deeper(indent: Vec<u8>) -> Vec<u8> {
        [indent.as_slice(), Self::unit(&indent)].concat()
    }
    /// Indent for a new member of `object`; `parent` is the start of the member that holds it.
    fn member_indent(&self, object: &Object, parent: Option<usize>) -> Option<Vec<u8>> {
        if let Some(last) = object.members.last() {
            return self.indent(last.start);
        }
        match parent {
            Some(parent) => self.indent(parent).map(Self::deeper),
            None => self.text[object.open + 1..object.close]
                .contains(&b'\n')
                .then(|| Self::deeper(Vec::new())),
        }
    }
    /// `"name": value`; `value` is laid out at `indent` unless it is `raw`.
    fn entry(&self, name: &str, value: &[u8], raw: bool, indent: Option<&[u8]>) -> Bytes {
        let key = Zeroizing::new(serde_json::to_vec(name).unwrap_or_default());
        let colon: &[u8] = if indent.is_some() { b": " } else { b":" };
        let laid = match indent {
            Some(indent) if !raw => Some(self.render(value, indent)),
            None if self.fixed_indent && !raw => Some(self.render(value, b"    ")),
            _ => None,
        };
        let value = laid.as_deref().map_or(value, |laid| &laid[..]);
        splice(&[], 0..0, &[&key, colon, value])
    }
    fn render(&self, value: &[u8], indent: &[u8]) -> Bytes {
        let indent = if self.fixed_indent {
            b"    ".as_slice()
        } else {
            indent
        };
        let unit = if self.fixed_indent {
            b"  ".as_slice()
        } else {
            Self::unit(indent)
        };
        let mut size = 0;
        pretty(value, indent, unit, self.newline, &mut |part| {
            size += part.len()
        });
        let mut output = Zeroizing::new(Vec::with_capacity(size));
        pretty(value, indent, unit, self.newline, &mut |part| {
            output.extend_from_slice(part)
        });
        output
    }
    /// Inserts `entry` before member `before` or after the last member. It reuses the
    /// separator of a neighbour, so `remove` gives back the exact bytes.
    fn insert(
        &mut self,
        object: &Object,
        before: Option<usize>,
        entry: &[u8],
        top: bool,
        indent: Option<&[u8]>,
    ) {
        let text = &self.text;
        let gap = |index: usize| -> &[u8] {
            let start = match index {
                0 => object.open + 1,
                n => skip_space(text, object.members[n - 1].value.end) + 1,
            };
            &text[start..object.members[index].start]
        };
        let output = match (before, object.members.len()) {
            (Some(index), _) => {
                let at = object.members[index].start;
                splice(text, at..at, &[entry, b",", gap(index)])
            }
            (None, 0) => {
                let at = object.open + 1;
                match indent {
                    // An inner `{}` gets a full layout; `remove` collapses it to `{}` again.
                    Some(inner) if !top && object.close == at => {
                        let outer = &inner[..inner.len() - Self::unit(inner).len()];
                        splice(
                            text,
                            at..at,
                            &[self.newline, inner, entry, self.newline, outer],
                        )
                    }
                    Some(inner) => splice(text, at..at, &[self.newline, inner, entry]),
                    None => splice(text, at..at, &[entry]),
                }
            }
            (None, n) => {
                let at = object.members[n - 1].value.end;
                splice(text, at..at, &[b",", gap(n - 1), entry])
            }
        };
        self.text = output;
    }
    fn remove(&mut self, object: &Object, index: usize, top: bool) {
        let member = &object.members[index];
        let range = if index > 0 {
            object.members[index - 1].value.end..member.value.end
        } else if let Some(next) = object.members.get(1) {
            member.start..next.start
        } else if top {
            object.open + 1..member.value.end
        } else {
            object.open + 1..object.close
        };
        self.text = splice(&self.text, range, &[]);
    }
    fn ensure_servers(&mut self) -> Result<(), FileError> {
        let layout = self.layout()?;
        if layout.servers.is_some() {
            return Ok(());
        }
        let indent = self.member_indent(&layout.top, layout.holder);
        let entry: &[u8] = if indent.is_some() {
            b"\"mcpServers\": {}"
        } else {
            b"\"mcpServers\":{}"
        };
        let top = layout.holder.is_none();
        self.insert(&layout.top, None, entry, top, indent.as_deref());
        Ok(())
    }
    /// Sets server `name`. A present member keeps its key and separator; only the
    /// value changes. `raw` values (baselines) are written verbatim.
    fn set(
        &mut self,
        name: &str,
        value: &[u8],
        raw: bool,
        appended: &BTreeSet<&str>,
    ) -> Result<(), FileError> {
        self.ensure_servers()?;
        let layout = self.layout()?;
        let (key, servers) = layout.servers.ok_or(FileError)?;
        if let Some(member) = servers.members.iter().find(|member| member.key == name) {
            let laid = match self.indent(member.start) {
                Some(indent) if !raw => Some(self.render(value, &indent)),
                None if self.fixed_indent && !raw => Some(self.render(value, b"    ")),
                _ => None,
            };
            let value = laid.as_deref().map_or(value, |laid| &laid[..]);
            self.text = splice(&self.text, member.value.clone(), &[value]);
            return Ok(());
        }
        let before = servers
            .members
            .iter()
            .position(|other| other.key.as_str() > name && appended.contains(other.key.as_str()));
        let indent = self.member_indent(&servers, Some(layout.top.members[key].start));
        let entry = self.entry(name, value, raw, indent.as_deref());
        self.insert(&servers, before, &entry, false, indent.as_deref());
        Ok(())
    }
    fn unset(&mut self, name: &str) -> Result<(), FileError> {
        let layout = self.layout()?;
        if let Some((_, servers)) = layout.servers {
            if let Some(index) = servers.members.iter().position(|member| member.key == name) {
                self.remove(&servers, index, false);
            }
        }
        Ok(())
    }
    /// Removes an empty `mcpServers` member that Seiri added.
    fn drop_empty_servers(&mut self) -> Result<(), FileError> {
        let layout = self.layout()?;
        if let Some((index, servers)) = layout.servers {
            if servers.members.is_empty() {
                self.remove(&layout.top, index, layout.holder.is_none());
            }
        }
        Ok(())
    }
}

/// A server that Seiri owns, with its values read from the encrypted backups.
pub(crate) struct Owned<'a> {
    pub name: &'a str,
    pub written: &'a [u8],
    pub baseline: Option<&'a [u8]>,
}
/// Where the baseline of a server that stays owned lives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Baseline {
    /// The previous baseline location.
    Keep,
    /// The member in the before side of this transaction.
    Current,
    Absent,
}
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpRow {
    pub name: String,
    /// `add`, `replace`, `unchanged`, `restore`, `remove` or `released`.
    pub action: &'static str,
    pub changed_outside: bool,
}
pub(crate) struct Outcome {
    pub bytes: Option<Bytes>,
    pub servers: Vec<(String, Baseline)>,
    pub rows: Vec<McpRow>,
    pub created_file: bool,
    pub created_key: bool,
}

/// Plans the new file. `created_*` come from the previous state when Seiri owns servers.
///
/// A project scope needs the file and its member; it never creates either, so
/// `created_file` stays false there.
pub(crate) fn plan(
    current: Option<&[u8]>,
    scope: Scope<'_>,
    wanted: &BTreeMap<String, Bytes>,
    owned: &[Owned<'_>],
    created: Option<(bool, bool)>,
) -> Result<Outcome, FileError> {
    plan_with_format(current, scope, wanted, owned, created, false)
}

pub(crate) fn plan_antigravity(
    current: Option<&[u8]>,
    scope: Scope<'_>,
    wanted: &BTreeMap<String, Bytes>,
    owned: &[Owned<'_>],
    created: Option<(bool, bool)>,
) -> Result<Outcome, FileError> {
    plan_with_format(current, scope, wanted, owned, created, true)
}

fn plan_with_format(
    current: Option<&[u8]>,
    scope: Scope<'_>,
    wanted: &BTreeMap<String, Bytes>,
    owned: &[Owned<'_>],
    created: Option<(bool, bool)>,
    fixed_indent: bool,
) -> Result<Outcome, FileError> {
    let text = match current {
        Some(bytes) => {
            validate(bytes, scope)?;
            Zeroizing::new(bytes.to_vec())
        }
        None if scope == Scope::Global => Zeroizing::new(b"{\n}\n".to_vec()),
        None => return Err(FileError),
    };
    let mut editor = Editor::new(text, scope);
    editor.fixed_indent = fixed_indent;
    let had_key = current.is_some() && editor.layout()?.servers.is_some();
    let (created_file, created_key) = match created {
        Some((file, key)) => (file || current.is_none(), key || !had_key),
        None => (current.is_none(), !had_key),
    };
    let previous: BTreeMap<&str, &Owned<'_>> =
        owned.iter().map(|owned| (owned.name, owned)).collect();
    let names: BTreeSet<&str> = wanted
        .keys()
        .map(String::as_str)
        .chain(previous.keys().copied())
        .collect();
    let present: BTreeSet<String> = current
        .map(|bytes| server_names(bytes, scope))
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .collect();
    // Members that Seiri appends stay sorted, so A -> B -> A gives the same order.
    let appended: BTreeSet<&str> = names
        .iter()
        .copied()
        .filter(|name| match previous.get(name) {
            Some(owned) => owned.baseline.is_none(),
            None => !present.contains(*name),
        })
        .collect();
    let mut servers = Vec::new();
    let mut rows = Vec::new();
    for name in names {
        let value = current
            .map(|bytes| member(bytes, scope, name))
            .transpose()?
            .flatten();
        let value = value.map(|value| Zeroizing::new(value.to_vec()));
        let managed = previous.get(name).copied();
        let changed_outside = managed
            .is_some_and(|managed| !same(value.as_deref().map(|v| &v[..]), Some(managed.written)));
        let action = if let Some(resolved) = wanted.get(name) {
            let baseline = match (managed, &value) {
                (Some(_), _) if !changed_outside => Baseline::Keep,
                (_, Some(_)) => Baseline::Current,
                (_, None) => Baseline::Absent,
            };
            servers.push((name.to_owned(), baseline));
            match &value {
                Some(value) if same_json(value, resolved) => "unchanged",
                Some(_) => {
                    editor.set(name, resolved, false, &appended)?;
                    "replace"
                }
                None => {
                    editor.set(name, resolved, false, &appended)?;
                    "add"
                }
            }
        } else {
            let managed = managed.ok_or(FileError)?;
            if changed_outside {
                "released"
            } else if let Some(baseline) = managed.baseline {
                editor.set(name, baseline, true, &appended)?;
                "restore"
            } else {
                editor.unset(name)?;
                "remove"
            }
        };
        rows.push(McpRow {
            name: name.to_owned(),
            action,
            changed_outside,
        });
    }
    if servers.is_empty() {
        if created_key {
            editor.drop_empty_servers()?;
        }
        if created_file && editor.layout()?.top.members.is_empty() {
            return Ok(Outcome {
                bytes: None,
                servers,
                rows,
                created_file,
                created_key,
            });
        }
    }
    Ok(Outcome {
        bytes: Some(editor.text),
        servers,
        rows,
        created_file,
        created_key,
    })
}

/// Server-level undo: reverts each server that differs between `before` and `after`,
/// only if `current` still holds the `after` value. `None` is a conflict.
pub(crate) fn revert(
    before: Option<&[u8]>,
    after: Option<&[u8]>,
    current: &[u8],
    scope: Scope<'_>,
) -> Option<Bytes> {
    let names: BTreeSet<String> = [before, after]
        .into_iter()
        .flatten()
        .map(|bytes| server_names(bytes, scope))
        .collect::<Result<Vec<_>, _>>()
        .ok()?
        .into_iter()
        .flatten()
        .collect();
    let mut editor = Editor::new(Zeroizing::new(current.to_vec()), scope);
    let none = BTreeSet::new();
    for name in &names {
        let old = before.and_then(|bytes| member(bytes, scope, name).ok().flatten());
        let new = after.and_then(|bytes| member(bytes, scope, name).ok().flatten());
        if same(old, new) {
            continue;
        }
        let now = member(&editor.text, scope, name)
            .ok()?
            .map(|v| Zeroizing::new(v.to_vec()));
        if !same(now.as_deref().map(|v| &v[..]), new) {
            return None;
        }
        match old {
            Some(old) => editor.set(name, old, true, &none).ok()?,
            None => editor.unset(name).ok()?,
        }
    }
    let had_key = before
        .map(|bytes| scan(bytes, scope).map(|layout| layout.servers.is_some()))
        .transpose()
        .ok()?
        .unwrap_or(false);
    if !had_key {
        editor.drop_empty_servers().ok()?;
    }
    Some(editor.text)
}

#[cfg(test)]
mod tests;
