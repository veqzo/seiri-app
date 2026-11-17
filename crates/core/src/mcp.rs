//! Explicit MCP import. Payloads never cross IPC or enter the neutral library.
use crate::{
    profile_store::{check_directory, publish, validate_name},
    safe_fs,
};
use serde::{
    de::{MapAccess, Visitor},
    ser::SerializeMap,
    Deserialize, Deserializer, Serialize, Serializer,
};
use serde_json::value::RawValue;
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

mod antigravity;
mod codex;
pub use antigravity::AntigravityResolveError;
pub use codex::CodexResolveError;

pub const MAX_SECRET_BYTES: usize = 2048;
pub const MAX_RESOLVED_BYTES: usize = 16 * 1024;
const MAX_SERVERS: usize = 128;
const SERVICE: &str = "dev.veqzo.seiri.mcp";
const FIELDS: &[&str] = &["command", "args", "env", "url", "headers"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpError {
    Invalid,
    Unavailable,
    Limit,
}
impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "The MCP configuration is invalid or uses an unsafe path. Check the source and retry.",
            Self::Unavailable => "MCP storage is unavailable. Check folder permissions and the OS keyring, then retry.",
            Self::Limit => "The MCP configuration exceeds an import limit. Reduce its size and retry.",
        })
    }
}
impl std::error::Error for McpError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecretWriteError {
    Exists,
    BeforeWrite,
    MayHaveWritten,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecretCleanupError;

/// Implementations must never log payloads. Error phases determine safe rollback.
pub trait SecretStore {
    fn put_new(&mut self, id: &str, bytes: &[u8]) -> Result<(), SecretWriteError>;
    fn delete(&mut self, id: &str) -> Result<(), SecretCleanupError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecretReadError;

/// Read only Seiri-owned records. Implementations must not log IDs or payloads.
pub trait SecretReader {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError>;
}

pub struct NativeSecretStore;
impl SecretReader for NativeSecretStore {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        if !valid_id(id) {
            return Err(SecretReadError);
        }
        let bytes = Zeroizing::new(
            native_entry(id)
                .map_err(|_| SecretReadError)?
                .get_secret()
                .map_err(|_| SecretReadError)?,
        );
        if bytes.len() > MAX_SECRET_BYTES {
            return Err(SecretReadError);
        }
        Ok(bytes)
    }
}
impl SecretStore for NativeSecretStore {
    fn put_new(&mut self, id: &str, bytes: &[u8]) -> Result<(), SecretWriteError> {
        if !valid_id(id) || bytes.len() > MAX_SECRET_BYTES {
            return Err(SecretWriteError::BeforeWrite);
        }
        if !cfg!(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux"
        )) {
            return Err(SecretWriteError::BeforeWrite);
        }
        let entry = native_entry(id).map_err(|_| SecretWriteError::BeforeWrite)?;
        match entry.get_secret() {
            Ok(bytes) => {
                let _existing = Zeroizing::new(bytes);
                return Err(SecretWriteError::Exists);
            }
            Err(keyring::Error::NoEntry) => (),
            Err(_) => return Err(SecretWriteError::BeforeWrite),
        }
        entry
            .set_secret(bytes)
            .map_err(|_| SecretWriteError::MayHaveWritten)
    }
    fn delete(&mut self, id: &str) -> Result<(), SecretCleanupError> {
        if !valid_id(id)
            || !cfg!(any(
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))
        {
            return Err(SecretCleanupError);
        }
        let entry = native_entry(id).map_err(|_| SecretCleanupError)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(SecretCleanupError),
        }
    }
}

/// Fixed keyring id of the backup key. It is outside the `seiri/<name>/mcp-` record space.
const BACKUP_KEY: &str = "seiri-backup-key-v1";
impl crate::backup_crypto::BackupKeys for NativeSecretStore {
    fn backup_key(
        &self,
        create: bool,
    ) -> Result<Zeroizing<[u8; 32]>, crate::backup_crypto::BackupKeyError> {
        use crate::backup_crypto::BackupKeyError;
        let entry = native_entry(BACKUP_KEY).map_err(|_| BackupKeyError)?;
        let mut key = Zeroizing::new([0u8; 32]);
        match entry.get_secret() {
            Ok(bytes) => {
                let bytes = Zeroizing::new(bytes);
                if bytes.len() != key.len() {
                    return Err(BackupKeyError);
                }
                key.copy_from_slice(&bytes);
            }
            // Callers hold the transaction lock, so two creations cannot race.
            Err(keyring::Error::NoEntry) if create => {
                getrandom::fill(key.as_mut_slice()).map_err(|_| BackupKeyError)?;
                entry
                    .set_secret(key.as_slice())
                    .map_err(|_| BackupKeyError)?;
            }
            Err(_) => return Err(BackupKeyError),
        }
        Ok(key)
    }
}

// Bypass the process-global default builder: production cannot select a mock store.
fn native_entry(id: &str) -> Result<keyring::Entry, ()> {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    use keyring::api::CredentialStoreApi;
    #[cfg(target_os = "windows")]
    let store = windows_native_keyring_store::Store::new().map_err(|_| ())?;
    #[cfg(target_os = "macos")]
    let store = apple_native_keyring_store::keychain::Store::new().map_err(|_| ())?;
    #[cfg(target_os = "linux")]
    let store = dbus_secret_service_keyring_store::Store::new().map_err(|_| ())?;
    #[cfg(target_os = "windows")]
    {
        let modifiers = std::collections::HashMap::from([("persistence", "Local")]);
        store.build(SERVICE, id, Some(&modifiers)).map_err(|_| ())
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        store.build(SERVICE, id, None).map_err(|_| ())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = id;
        Err(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Stdio,
    Http,
    Sse,
}
impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretRef {
    #[serde(rename = "$secret")]
    id: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Extra {
    claude: SecretRef,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    name: String,
    transport: Transport,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<SecretRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    args: Option<SecretRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    env: Option<SecretRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<SecretRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    headers: Option<SecretRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    extra: Option<Extra>,
}

struct PendingSecret {
    id: String,
    bytes: Zeroizing<Vec<u8>>,
}
struct Prepared {
    document: Document,
    secrets: Vec<PendingSecret>,
}

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub imported: usize,
    pub conflicts: usize,
    pub rejected: usize,
    pub failed: usize,
    pub cleanup_failed: usize,
    pub source_missing: bool,
}

/// Only public, generated metadata is returned for the Library UI.
pub struct McpSummary {
    pub transport: Transport,
    pub bytes: usize,
}

pub struct McpLibrary {
    root: PathBuf,
}
pub(crate) fn summary_from_bytes(name: &str, bytes: &[u8]) -> Result<McpSummary, McpError> {
    let document: Document = serde_json::from_slice(bytes).map_err(|_| McpError::Invalid)?;
    validate_document(&document, name)?;
    Ok(McpSummary {
        transport: document.transport,
        bytes: bytes.len(),
    })
}

impl McpLibrary {
    pub fn new(seiri_root: PathBuf) -> Self {
        Self { root: seiri_root }
    }

    pub fn summary(&self, name: &str) -> Result<McpSummary, McpError> {
        validate_name(name).map_err(|_| McpError::Invalid)?;
        let root = safe_fs::open_root(&self.root.join("library")).map_err(map_io)?;
        let bytes = Zeroizing::new(
            safe_fs::read(
                &root,
                &Path::new("mcp").join(format!("{name}.json")),
                256 * 1024,
            )
            .map_err(map_io)?,
        );
        summary_from_bytes(name, &bytes)
    }

    pub fn preview(&self, name: &str) -> Result<String, McpError> {
        let summary = self.summary(name)?;
        Ok(format!("MCP server: {name}\nTransport: {}\nConfiguration: protected references only\nPayload values are stored in the OS keyring.\nSelecting this server does not connect or activate it.", summary.transport.as_str()))
    }

    /// Native-only adapter input. Never expose this result through IPC or previews.
    pub fn resolve_claude(
        &self,
        name: &str,
        reader: &dyn SecretReader,
    ) -> Result<Zeroizing<Vec<u8>>, McpError> {
        validate_name(name).map_err(|_| McpError::Invalid)?;
        let root = safe_fs::open_root(&self.root.join("library")).map_err(map_io)?;
        let bytes = Zeroizing::new(
            safe_fs::read(
                &root,
                &Path::new("mcp").join(format!("{name}.json")),
                256 * 1024,
            )
            .map_err(map_io)?,
        );
        let document: Document = serde_json::from_slice(&bytes).map_err(|_| McpError::Invalid)?;
        validate_document(&document, name)?;
        let mut values = Vec::new();
        for (field, reference) in [
            ("command", document.command.as_ref()),
            ("args", document.args.as_ref()),
            ("env", document.env.as_ref()),
            ("url", document.url.as_ref()),
            ("headers", document.headers.as_ref()),
            ("extra", document.extra.as_ref().map(|extra| &extra.claude)),
        ] {
            if let Some(reference) = reference {
                let value = reader
                    .read(&reference.id)
                    .map_err(|_| McpError::Unavailable)?;
                if value.len() > MAX_SECRET_BYTES {
                    return Err(McpError::Limit);
                }
                values.push((field, value));
            }
        }
        // Fixed storage prevents plaintext reallocations while rendering.
        let mut output = Zeroizing::new(vec![0; MAX_RESOLVED_BYTES]);
        let mut writer = io::Cursor::new(output.as_mut_slice());
        {
            let mut serializer = serde_json::Serializer::new(&mut writer);
            let mut map = serializer
                .serialize_map(None)
                .map_err(|_| McpError::Invalid)?;
            map.serialize_entry("type", document.transport.as_str())
                .map_err(|_| McpError::Limit)?;
            for (field, bytes) in &values {
                if *field == "extra" {
                    let extra: RawObject<'_> =
                        serde_json::from_slice(bytes).map_err(|_| McpError::Invalid)?;
                    for (key, value) in &extra.0 {
                        if key.as_str() == "type" || FIELDS.contains(&key.as_str()) {
                            return Err(McpError::Invalid);
                        }
                        map.serialize_entry(key.as_str(), value)
                            .map_err(|_| McpError::Limit)?;
                    }
                } else {
                    let value: &RawValue =
                        serde_json::from_slice(bytes).map_err(|_| McpError::Invalid)?;
                    map.serialize_entry(field, value)
                        .map_err(|_| McpError::Limit)?;
                }
            }
            map.end().map_err(|_| McpError::Limit)?;
        }
        let length = writer.position() as usize;
        output.truncate(length);
        let raw: &RawValue = serde_json::from_slice(&output).map_err(|_| McpError::Invalid)?;
        inspect(raw, true)?;
        Ok(output)
    }

    pub fn import_claude(
        &self,
        home: &Path,
        store: &mut dyn SecretStore,
    ) -> Result<ImportReport, McpError> {
        let home = safe_fs::open_root(home).map_err(map_io)?;
        let source = match safe_fs::read_mcp_config(&home) {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(ImportReport {
                    source_missing: true,
                    ..Default::default()
                })
            }
            Err(error) => return Err(map_io(error)),
        };
        #[derive(Deserialize)]
        struct Source<'a> {
            #[serde(borrow, default, rename = "mcpServers", deserialize_with = "some_raw")]
            servers: Option<&'a RawValue>,
        }
        let source_config: Source<'_> =
            serde_json::from_slice(&source).map_err(|_| McpError::Invalid)?;
        let Some(servers) = source_config.servers else {
            return Ok(ImportReport::default());
        };
        let servers: RawObject<'_> =
            serde_json::from_str(servers.get()).map_err(|_| McpError::Invalid)?;
        if servers.0.len() > MAX_SERVERS {
            return Err(McpError::Limit);
        }
        let mut report = ImportReport::default();
        for (name, raw) in &servers.0 {
            if validate_name(name).is_err()
                || !safe_fs::permitted_component(&format!("{}.json", name.as_str()))
            {
                report.rejected += 1;
                continue;
            }
            let parent = self.root.join("library").join("mcp");
            let destination = parent.join(format!("{}.json", name.as_str()));
            // Do not inspect or replace an existing destination's secrets.
            match fs::symlink_metadata(&destination) {
                Ok(_) => {
                    report.conflicts += 1;
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(_) => {
                    report.failed += 1;
                    continue;
                }
            }
            let prepared = match prepare(name, raw) {
                Ok(prepared) => prepared,
                Err(McpError::Unavailable) => {
                    report.failed += 1;
                    continue;
                }
                Err(_) => {
                    report.rejected += 1;
                    continue;
                }
            };
            let encoded = match serde_json::to_vec_pretty(&prepared.document) {
                Ok(bytes) => bytes,
                Err(_) => {
                    report.rejected += 1;
                    continue;
                }
            };
            if prepare_directories(&self.root).is_err() {
                report.failed += 1;
                continue;
            }
            let mut created = Vec::new();
            let mut failed = false;
            for secret in &prepared.secrets {
                match store.put_new(&secret.id, &secret.bytes) {
                    Ok(()) => created.push(secret.id.as_str()),
                    Err(error) => {
                        if error == SecretWriteError::MayHaveWritten {
                            created.push(secret.id.as_str());
                        }
                        failed = true;
                        break;
                    }
                }
            }
            if !failed && publish(&destination, &encoded).is_ok() {
                report.imported += 1;
                continue;
            }
            report.failed += 1;
            for id in created.into_iter().rev() {
                if store.delete(id).is_err() {
                    report.cleanup_failed += 1;
                }
            }
        }
        Ok(report)
    }
}

fn prepare_directories(root: &Path) -> Result<(), McpError> {
    for path in [
        root.to_owned(),
        root.join("library"),
        root.join("library/mcp"),
    ] {
        check_directory(&path, true).map_err(|_| McpError::Unavailable)?;
    }
    Ok(())
}
fn map_io(error: io::Error) -> McpError {
    match error.kind() {
        io::ErrorKind::InvalidInput => McpError::Invalid,
        io::ErrorKind::FileTooLarge => McpError::Limit,
        _ => McpError::Unavailable,
    }
}

fn valid_id(id: &str) -> bool {
    let parts: Vec<_> = id.split('/').collect();
    if parts.len() != 3 || parts[0] != "seiri" || validate_name(parts[1]).is_err() {
        return false;
    }
    let Some(suffix) = parts[2].strip_prefix("mcp-") else {
        return false;
    };
    let Some((nonce, field)) = suffix.split_once('-') else {
        return false;
    };
    nonce.len() == 32
        && nonce
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && (FIELDS.contains(&field) || field == "extra")
}

fn validate_document(document: &Document, name: &str) -> Result<(), McpError> {
    if document.name != name || validate_name(name).is_err() {
        return Err(McpError::Invalid);
    }
    if document.transport == Transport::Stdio {
        if document.command.is_none() || document.url.is_some() || document.headers.is_some() {
            return Err(McpError::Invalid);
        }
    } else if document.url.is_none()
        || document.command.is_some()
        || document.args.is_some()
        || document.env.is_some()
    {
        return Err(McpError::Invalid);
    }
    for (field, value) in [
        ("command", &document.command),
        ("args", &document.args),
        ("env", &document.env),
        ("url", &document.url),
        ("headers", &document.headers),
    ] {
        if let Some(value) = value {
            validate_reference(&value.id, name, field)?;
        }
    }
    if let Some(extra) = &document.extra {
        validate_reference(&extra.claude.id, name, "extra")?;
    }
    Ok(())
}
fn validate_reference(id: &str, name: &str, field: &str) -> Result<(), McpError> {
    if !valid_id(id)
        || !id.starts_with(&format!("seiri/{name}/"))
        || !id.ends_with(&format!("-{field}"))
    {
        return Err(McpError::Invalid);
    }
    Ok(())
}

struct Inspected<'a> {
    transport: Transport,
    source: RawObject<'a>,
    command: Option<&'a RawValue>,
    args: Option<&'a RawValue>,
    env: Option<&'a RawValue>,
    url: Option<&'a RawValue>,
    headers: Option<&'a RawValue>,
}

fn inspect(raw: &RawValue, normalized: bool) -> Result<Inspected<'_>, McpError> {
    // Resolution inserts a canonical type, including when import had no type.
    let mut source: RawObject<'_, 129> =
        serde_json::from_str(raw.get()).map_err(|_| McpError::Invalid)?;
    if source.0.len() > MAX_SERVERS + usize::from(normalized) {
        return Err(McpError::Invalid);
    }
    let kind = source.take("type").map(decode_string).transpose()?;
    let transport = match kind.as_ref().map(|value| value.as_str()) {
        None | Some("stdio") => Transport::Stdio,
        Some("http" | "streamable-http") => Transport::Http,
        Some("sse") => Transport::Sse,
        _ => return Err(McpError::Invalid),
    };
    let command = source.take("command");
    let args = source.take("args");
    let env = source.take("env");
    let url = source.take("url");
    let headers = source.take("headers");
    if transport == Transport::Stdio {
        if decode_string(command.ok_or(McpError::Invalid)?)?
            .trim()
            .is_empty()
            || url.is_some()
            || headers.is_some()
        {
            return Err(McpError::Invalid);
        }
    } else {
        if command.is_some() || args.is_some() || env.is_some() {
            return Err(McpError::Invalid);
        }
        let url = decode_string(url.ok_or(McpError::Invalid)?)?;
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .ok_or(McpError::Invalid)?;
        if rest.split(['/', '?', '#']).next().is_none_or(str::is_empty)
            || url.chars().any(char::is_whitespace)
        {
            return Err(McpError::Invalid);
        }
    }
    if let Some(args) = args {
        let values: Vec<&RawValue> =
            serde_json::from_str(args.get()).map_err(|_| McpError::Invalid)?;
        if values.len() > 256 || values.iter().any(|value| !value.get().starts_with('"')) {
            return Err(McpError::Invalid);
        }
    }
    for map in [env, headers].into_iter().flatten() {
        let fields: RawObject<'_> =
            serde_json::from_str(map.get()).map_err(|_| McpError::Invalid)?;
        if fields
            .0
            .iter()
            .any(|(_, value)| !value.get().starts_with('"'))
        {
            return Err(McpError::Invalid);
        }
    }
    Ok(Inspected {
        transport,
        source: RawObject(source.0),
        command,
        args,
        env,
        url,
        headers,
    })
}

fn prepare(name: &str, raw: &RawValue) -> Result<Prepared, McpError> {
    let Inspected {
        transport,
        source,
        command,
        args,
        env,
        url,
        headers,
    } = inspect(raw, false)?;
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| McpError::Unavailable)?;
    let nonce: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut prepared = Prepared {
        document: Document {
            name: name.to_owned(),
            transport,
            command: None,
            args: None,
            env: None,
            url: None,
            headers: None,
            extra: None,
        },
        secrets: vec![],
    };
    for (field, value) in [
        ("command", command),
        ("args", args),
        ("env", env),
        ("url", url),
        ("headers", headers),
    ] {
        if let Some(value) = value {
            let reference = protected(
                name,
                &nonce,
                field,
                Zeroizing::new(value.get().as_bytes().to_vec()),
                &mut prepared.secrets,
            )?;
            match field {
                "command" => prepared.document.command = Some(reference),
                "args" => prepared.document.args = Some(reference),
                "env" => prepared.document.env = Some(reference),
                "url" => prepared.document.url = Some(reference),
                "headers" => prepared.document.headers = Some(reference),
                _ => unreachable!(),
            }
        }
    }
    if !source.0.is_empty() {
        let mut buffer = Zeroizing::new([0u8; MAX_SECRET_BYTES]);
        let mut writer = io::Cursor::new(buffer.as_mut_slice());
        serde_json::to_writer(&mut writer, &source).map_err(|_| McpError::Limit)?;
        let length = writer.position() as usize;
        let bytes = Zeroizing::new(buffer[..length].to_vec());
        prepared.document.extra = Some(Extra {
            claude: protected(name, &nonce, "extra", bytes, &mut prepared.secrets)?,
        });
    }
    Ok(prepared)
}
fn decode_string(raw: &RawValue) -> Result<Zeroizing<String>, McpError> {
    serde_json::from_str(raw.get())
        .map(Zeroizing::new)
        .map_err(|_| McpError::Invalid)
}
fn some_raw<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(deserializer).map(Some)
}
fn protected(
    name: &str,
    nonce: &str,
    field: &str,
    bytes: Zeroizing<Vec<u8>>,
    secrets: &mut Vec<PendingSecret>,
) -> Result<SecretRef, McpError> {
    if bytes.len() > MAX_SECRET_BYTES {
        return Err(McpError::Limit);
    }
    let id = format!("seiri/{name}/mcp-{nonce}-{field}");
    secrets.push(PendingSecret {
        id: id.clone(),
        bytes,
    });
    Ok(SecretRef { id })
}

/// Borrow values and zeroize owned key buffers; reject ambiguous duplicate keys.
struct RawObject<'a, const LIMIT: usize = MAX_SERVERS>(Vec<(Zeroizing<String>, &'a RawValue)>);
impl<'a, const LIMIT: usize> RawObject<'a, LIMIT> {
    fn take(&mut self, name: &str) -> Option<&'a RawValue> {
        self.0
            .iter()
            .position(|(key, _)| key.as_str() == name)
            .map(|index| self.0.remove(index).1)
    }
}
impl<'de, const LIMIT: usize> Deserialize<'de> for RawObject<'de, LIMIT> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<const LIMIT: usize>;
        impl<'de, const LIMIT: usize> Visitor<'de> for ObjectVisitor<LIMIT> {
            type Value = RawObject<'de, LIMIT>;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a bounded JSON object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut entries: Vec<(Zeroizing<String>, &'de RawValue)> = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let key = Zeroizing::new(key);
                    if entries.len() >= LIMIT
                        || entries
                            .iter()
                            .any(|(previous, _)| previous.as_str() == key.as_str())
                    {
                        return Err(serde::de::Error::custom("Invalid object entries"));
                    }
                    entries.push((key, map.next_value()?));
                }
                Ok(RawObject(entries))
            }
        }
        deserializer.deserialize_map(ObjectVisitor::<LIMIT>)
    }
}
impl<const LIMIT: usize> Serialize for RawObject<'_, LIMIT> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key.as_str(), value)?;
        }
        map.end()
    }
}
