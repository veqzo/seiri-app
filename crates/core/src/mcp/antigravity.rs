//! Resolution of library servers into Antigravity `mcp_config.json` values
//! ([ADR 0036]). The library documents are validated by the shared neutral resolver
//! before any secret is read; this module only renders the neutral description.
//!
//! [ADR 0036]: ../../../../docs/adr/0036-antigravity-adapter-contract.md
use super::{CodexResolveError, McpError, McpLibrary, SecretReader, MAX_RESOLVED_BYTES};
use crate::codex_toml::{Secret, ServerSpec, ServerTransport};
use std::{collections::BTreeMap, fmt, io};
use zeroize::Zeroizing;

/// JSON escaping grows a byte up to six times; the buffer never reallocates.
const OUTPUT_BYTES: usize = MAX_RESOLVED_BYTES * 6 + 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AntigravityResolveError {
    /// `sse` has no Antigravity mapping.
    Sse,
    /// A Claude `extra` payload has no Antigravity mapping.
    Extra,
    /// The name does not match `[A-Za-z0-9_-]{1,64}`.
    Name,
    /// An `env` or header key appears twice.
    Duplicate,
    Mcp(McpError),
}
impl From<McpError> for AntigravityResolveError {
    fn from(error: McpError) -> Self {
        Self::Mcp(error)
    }
}
impl From<CodexResolveError> for AntigravityResolveError {
    fn from(error: CodexResolveError) -> Self {
        match error {
            CodexResolveError::Sse => Self::Sse,
            CodexResolveError::Extra => Self::Extra,
            CodexResolveError::Name => Self::Name,
            CodexResolveError::Mcp(error) => Self::Mcp(error),
        }
    }
}
impl fmt::Display for AntigravityResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sse => f.write_str("Antigravity does not support SSE servers. Remove the server from the profile."),
            Self::Extra => f.write_str("The server has extra options that Antigravity cannot take. Remove the server from the profile."),
            Self::Name => f.write_str("The server name is not allowed for Antigravity. Use 1 to 64 letters, digits, - or _."),
            Self::Duplicate => f.write_str("The server repeats an environment or header key. Remove the duplicate."),
            Self::Mcp(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for AntigravityResolveError {}

impl McpLibrary {
    /// Native-only adapter input: one compact JSON object per selected server, keyed by
    /// name. Every document is validated before the first secret is read. Never expose
    /// the result through IPC or previews.
    pub fn resolve_antigravity_profile(
        &self,
        names: &[String],
        reader: &dyn SecretReader,
    ) -> Result<BTreeMap<String, Zeroizing<Vec<u8>>>, AntigravityResolveError> {
        let servers = self.resolve_codex_profile(names, reader)?;
        servers
            .iter()
            .map(|server| Ok((server.name.clone(), render(server)?)))
            .collect()
    }
}

/// Writes `{"args":[..],"command":..,"disabled":false,"env":{..}}` (stdio) or
/// `{"disabled":false,"headers":{..},"serverUrl":..}` (http) with sorted keys into one
/// fixed zeroized buffer. The splice indents the value at the member depth.
fn render(server: &ServerSpec) -> Result<Zeroizing<Vec<u8>>, AntigravityResolveError> {
    let mut output = Zeroizing::new(vec![0; OUTPUT_BYTES]);
    let mut writer = io::Cursor::new(output.as_mut_slice());
    match &server.transport {
        ServerTransport::Stdio { command, args, env } => {
            put(&mut writer, b"{")?;
            if !args.is_empty() {
                put(&mut writer, b"\"args\":[")?;
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        put(&mut writer, b",")?;
                    }
                    string(&mut writer, arg)?;
                }
                put(&mut writer, b"],")?;
            }
            put(&mut writer, b"\"command\":")?;
            string(&mut writer, command)?;
            put(&mut writer, b",\"disabled\":false")?;
            if !env.is_empty() {
                put(&mut writer, b",\"env\":")?;
                object(&mut writer, env)?;
            }
            put(&mut writer, b"}")?;
        }
        ServerTransport::Http { url, headers } => {
            put(&mut writer, b"{\"disabled\":false")?;
            if !headers.is_empty() {
                put(&mut writer, b",\"headers\":")?;
                object(&mut writer, headers)?;
            }
            put(&mut writer, b",\"serverUrl\":")?;
            string(&mut writer, url)?;
            put(&mut writer, b"}")?;
        }
    }
    let length = writer.position() as usize;
    output.truncate(length);
    Ok(output)
}

fn put(writer: &mut io::Cursor<&mut [u8]>, bytes: &[u8]) -> Result<(), AntigravityResolveError> {
    io::Write::write_all(writer, bytes).map_err(|_| McpError::Limit.into())
}

fn string(
    writer: &mut io::Cursor<&mut [u8]>,
    value: &Secret,
) -> Result<(), AntigravityResolveError> {
    serde_json::to_writer(writer, value.as_str()).map_err(|_| McpError::Limit.into())
}

/// A JSON object with sorted keys. A repeated key is an error, never a silent choice.
fn object(
    writer: &mut io::Cursor<&mut [u8]>,
    pairs: &[(Secret, Secret)],
) -> Result<(), AntigravityResolveError> {
    let mut sorted: Vec<&(Secret, Secret)> = pairs.iter().collect();
    sorted.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    if sorted.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(AntigravityResolveError::Duplicate);
    }
    put(writer, b"{")?;
    for (index, (key, value)) in sorted.into_iter().enumerate() {
        if index > 0 {
            put(writer, b",")?;
        }
        string(writer, key)?;
        put(writer, b":")?;
        string(writer, value)?;
    }
    put(writer, b"}")
}
