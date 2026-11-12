//! Per-key overlay of allowlisted top-level keys in `~/.claude/settings.json`
//! ([ADR 0025]). Pure functions: the caller reads and writes the file through
//! the transaction primitive. Edits splice bytes so that every other byte of
//! the file stays the same.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use toml_edit::TableLike;

const MAX_TEXT: usize = 128;
/// Upper bound for a stored baseline value, in bytes of JSON text.
const MAX_BASELINE: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    Text,
    Flag,
}
/// Keys that cannot run commands, change permissions or hold secrets.
const ALLOWED: [(&str, ValueKind); 4] = [
    ("model", ValueKind::Text),
    ("outputStyle", ValueKind::Text),
    ("language", ValueKind::Text),
    ("alwaysThinkingEnabled", ValueKind::Flag),
];

pub(crate) fn allowed(key: &str) -> bool {
    ALLOWED.iter().any(|(name, _)| *name == key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverlayError {
    /// A profile key outside the allowlist, a wrong value type or another agent.
    Key,
    /// `settings.json` is not a strict JSON object Seiri can edit.
    File,
}

/// Ownership of overlay keys, stored in the activation state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SettingsOwnership {
    /// The file did not exist before Seiri wrote the first key.
    pub created: bool,
    pub keys: Vec<OwnedKey>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnedKey {
    pub key: String,
    /// Canonical JSON text that Seiri wrote.
    pub written: String,
    /// Raw JSON text of the value before the overlay; `None` when absent.
    pub baseline: Option<String>,
}
impl SettingsOwnership {
    pub(crate) fn valid(&self) -> bool {
        let mut seen = BTreeSet::new();
        !self.keys.is_empty()
            && self.keys.len() <= ALLOWED.len()
            && self.keys.iter().all(|owned| {
                allowed(&owned.key)
                    && seen.insert(owned.key.as_str())
                    && canonical(&owned.written).as_deref() == Some(owned.written.as_str())
                    && owned
                        .baseline
                        .as_deref()
                        .is_none_or(|raw| raw.len() <= MAX_BASELINE && canonical(raw).is_some())
            })
    }
}

/// One preview row. Values are JSON text of allowlisted keys only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingRow {
    pub key: String,
    pub current: Option<String>,
    pub next: Option<String>,
    /// `set`, `unchanged`, `restore`, `remove` or `released`.
    pub action: &'static str,
    pub changed_outside: bool,
}

pub(crate) struct Outcome {
    pub bytes: Option<Vec<u8>>,
    pub owned: Option<SettingsOwnership>,
    pub rows: Vec<SettingRow>,
}

/// Validates the profile's `[settings]` table and returns key → JSON text.
pub(crate) fn desired(
    settings: Option<&dyn TableLike>,
) -> Result<BTreeMap<String, String>, OverlayError> {
    let mut wanted = BTreeMap::new();
    let Some(settings) = settings else {
        return Ok(wanted);
    };
    for (agent, item) in settings.iter() {
        let table = item.as_table_like().ok_or(OverlayError::Key)?;
        if agent != "claude" {
            if table.is_empty() {
                continue;
            }
            return Err(OverlayError::Key);
        }
        for (key, item) in table.iter() {
            let kind = ALLOWED
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, kind)| *kind)
                .ok_or(OverlayError::Key)?;
            let value = item.as_value().ok_or(OverlayError::Key)?;
            let json = match kind {
                ValueKind::Text => {
                    let text = value.as_str().ok_or(OverlayError::Key)?;
                    if text.is_empty()
                        || text.chars().count() > MAX_TEXT
                        || text.chars().any(|c| c.is_control() || format_char(c))
                    {
                        return Err(OverlayError::Key);
                    }
                    Value::from(text)
                }
                ValueKind::Flag => Value::from(value.as_bool().ok_or(OverlayError::Key)?),
            };
            wanted.insert(key.to_owned(), json.to_string());
        }
    }
    Ok(wanted)
}

/// Computes the new file bytes, the new ownership and the preview rows.
pub(crate) fn plan(
    current: Option<&[u8]>,
    wanted: &BTreeMap<String, String>,
    owned: Option<&SettingsOwnership>,
) -> Result<Outcome, OverlayError> {
    let mut text = match current {
        Some(bytes) => {
            let text = std::str::from_utf8(bytes).map_err(|_| OverlayError::File)?;
            scan(text)?;
            text.to_owned()
        }
        None => "{\n}\n".to_owned(),
    };
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let previous: BTreeMap<&str, &OwnedKey> = owned
        .map(|owned| {
            owned
                .keys
                .iter()
                .map(|key| (key.key.as_str(), key))
                .collect()
        })
        .unwrap_or_default();
    let names: BTreeSet<&str> = wanted
        .keys()
        .map(String::as_str)
        .chain(previous.keys().copied())
        .collect();
    // Members that Seiri appends. They stay sorted, so A -> B -> A gives the same order.
    let appended: BTreeSet<&str> = {
        let doc = scan(&text)?;
        names
            .iter()
            .copied()
            .filter(|name| match previous.get(name) {
                Some(managed) => managed.baseline.is_none(),
                None => !doc.members.iter().any(|member| member.key == *name),
            })
            .collect()
    };
    let mut keys = Vec::new();
    let mut rows = Vec::new();
    for name in names {
        let doc = scan(&text)?;
        let member = doc.members.iter().position(|member| member.key == name);
        let raw = member.map(|index| text[doc.members[index].value.clone()].to_owned());
        let shown = raw.as_deref().and_then(canonical).map(|value| clip(&value));
        let managed = previous.get(name).copied();
        let changed_outside = managed.is_some_and(|managed| {
            raw.as_deref().and_then(canonical) != Some(managed.written.clone())
        });
        let (next, action) = if let Some(value) = wanted.get(name) {
            let baseline = match managed {
                Some(managed) if !changed_outside => managed.baseline.clone(),
                _ => raw.clone(),
            };
            if baseline
                .as_ref()
                .is_some_and(|raw| raw.len() > MAX_BASELINE)
            {
                return Err(OverlayError::File);
            }
            keys.push(OwnedKey {
                key: name.to_owned(),
                written: value.clone(),
                baseline,
            });
            let action = if raw.as_deref().and_then(canonical).as_ref() == Some(value) {
                "unchanged"
            } else {
                let before = doc.members.iter().position(|other| {
                    other.key.as_str() > name && appended.contains(other.key.as_str())
                });
                set(&mut text, &doc, member.ok_or(before), name, value, newline);
                "set"
            };
            (Some(value.clone()), action)
        } else {
            let managed = managed.ok_or(OverlayError::File)?;
            if changed_outside {
                (shown.clone(), "released")
            } else if let Some(baseline) = &managed.baseline {
                set(&mut text, &doc, member.ok_or(None), name, baseline, newline);
                (canonical(baseline).map(|value| clip(&value)), "restore")
            } else {
                if let Some(index) = member {
                    remove(&mut text, &doc, index);
                }
                (None, "remove")
            }
        };
        rows.push(SettingRow {
            key: name.to_owned(),
            current: shown,
            next,
            action,
            changed_outside,
        });
    }
    // A file that the user deleted while Seiri owned keys counts as created again.
    let created = owned.map_or(current.is_none(), |owned| {
        owned.created || current.is_none()
    });
    let bytes =
        if keys.is_empty() && (current.is_none() || (created && scan(&text)?.members.is_empty())) {
            None
        } else {
            Some(text.into_bytes())
        };
    let owned = (!keys.is_empty()).then_some(SettingsOwnership { created, keys });
    Ok(Outcome { bytes, owned, rows })
}

/// Unicode format characters (bidi controls, zero-width marks) that could make
/// the preview show a value that differs from the written one.
fn format_char(c: char) -> bool {
    matches!(c as u32,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x180E | 0x200B..=0x200F
        | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB)
}

fn clip(value: &str) -> String {
    if value.chars().count() <= MAX_TEXT + 2 {
        value.to_owned()
    } else {
        let mut short: String = value.chars().take(MAX_TEXT).collect();
        short.push('…');
        short
    }
}

/// Canonical JSON text of a raw value, or `None` when it does not parse.
fn canonical(raw: &str) -> Option<String> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .map(|value| value.to_string())
}

/// Replaces the value of an existing member (`Ok`), or inserts a new member before
/// member `Err(Some(index))` or before the closing brace (`Err(None)`).
fn set(
    text: &mut String,
    doc: &Doc,
    member: Result<usize, Option<usize>>,
    key: &str,
    value: &str,
    newline: &str,
) {
    let before = match member {
        Ok(index) => {
            text.replace_range(doc.members[index].value.clone(), value);
            return;
        }
        Err(before) => before,
    };
    let entry = format!("{}: {value}", Value::from(key));
    // Reuse the separator before a neighbour member, so a later removal is exact.
    // `scan` guarantees whitespace only between a comma or `{` and a key.
    let gap = |index: usize| {
        let start = match index {
            0 => doc.open + 1,
            n => skip_space(text.as_bytes(), doc.members[n - 1].end) + 1,
        };
        text[start..doc.members[index].start].to_owned()
    };
    match (before, doc.members.len()) {
        (Some(index), _) => {
            let insert = format!("{entry},{}", gap(index));
            text.insert_str(doc.members[index].start, &insert);
        }
        (None, 0) => text.insert_str(doc.open + 1, &format!("{newline}  {entry}")),
        (None, n) => {
            let insert = format!(",{}{entry}", gap(n - 1));
            text.insert_str(doc.members[n - 1].end, &insert);
        }
    }
}

/// Removes a member together with the separator that `set` added before it.
fn remove(text: &mut String, doc: &Doc, index: usize) {
    let member = &doc.members[index];
    let range = if index > 0 {
        doc.members[index - 1].end..member.end
    } else if let Some(next) = doc.members.get(1) {
        member.start..next.start
    } else {
        doc.open + 1..member.end
    };
    text.replace_range(range, "");
}

struct Member {
    key: String,
    start: usize,
    value: std::ops::Range<usize>,
    end: usize,
}
struct Doc {
    open: usize,
    members: Vec<Member>,
}

/// Validates a strict JSON object with unique top-level keys and returns member spans.
fn scan(text: &str) -> Result<Doc, OverlayError> {
    let parsed: Value = serde_json::from_str(text).map_err(|_| OverlayError::File)?;
    if !parsed.is_object() {
        return Err(OverlayError::File);
    }
    let bytes = text.as_bytes();
    let mut at = skip_space(bytes, 0);
    if bytes.get(at) != Some(&b'{') {
        return Err(OverlayError::File);
    }
    let open = at;
    at += 1;
    let mut members = Vec::new();
    let mut seen = BTreeSet::new();
    loop {
        at = skip_space(bytes, at);
        match bytes.get(at) {
            Some(b'}') => break,
            Some(b'"') => {}
            _ => return Err(OverlayError::File),
        }
        let start = at;
        at = end_string(bytes, at)?;
        let key: String = serde_json::from_str(&text[start..at]).map_err(|_| OverlayError::File)?;
        if !seen.insert(key.clone()) {
            return Err(OverlayError::File);
        }
        at = skip_space(bytes, at);
        if bytes.get(at) != Some(&b':') {
            return Err(OverlayError::File);
        }
        let value_start = skip_space(bytes, at + 1);
        let value_end = end_value(bytes, value_start)?;
        members.push(Member {
            key,
            start,
            value: value_start..value_end,
            end: value_end,
        });
        at = skip_space(bytes, value_end);
        match bytes.get(at) {
            Some(b',') => at += 1,
            Some(b'}') => break,
            _ => return Err(OverlayError::File),
        }
    }
    Ok(Doc { open, members })
}

pub(crate) fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while matches!(bytes.get(at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        at += 1;
    }
    at
}
/// `at` points at an opening quote; returns the index after the closing quote.
pub(crate) fn end_string(bytes: &[u8], mut at: usize) -> Result<usize, OverlayError> {
    at += 1;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'\\' => at += 2,
            b'"' => return Ok(at + 1),
            _ => at += 1,
        }
    }
    Err(OverlayError::File)
}
pub(crate) fn end_value(bytes: &[u8], at: usize) -> Result<usize, OverlayError> {
    match bytes.get(at) {
        Some(b'"') => end_string(bytes, at),
        Some(b'{' | b'[') => {
            let mut depth = 0usize;
            let mut at = at;
            while let Some(&byte) = bytes.get(at) {
                match byte {
                    b'"' => {
                        at = end_string(bytes, at)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(at + 1);
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
            Err(OverlayError::File)
        }
        Some(_) => {
            let mut at = at;
            while bytes
                .get(at)
                .is_some_and(|byte| !b" \t\r\n,}]".contains(byte))
            {
                at += 1;
            }
            Ok(at)
        }
        None => Err(OverlayError::File),
    }
}

#[cfg(test)]
mod tests;
