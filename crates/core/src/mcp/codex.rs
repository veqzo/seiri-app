//! Conversion of the protected library document to the neutral Codex server description
//! ([ADR 0031]). Blockers are decided before any secret is read; resolved values stay in
//! zeroized buffers.
//!
//! [ADR 0031]: ../../../../docs/adr/0031-codex-adapter-contract.md
use super::{
    decode_string, map_io, validate_document, Document, McpError, McpLibrary, RawObject,
    SecretReader, SecretRef, Transport, MAX_RESOLVED_BYTES, MAX_SECRET_BYTES,
};
use crate::{
    codex_toml::{self, Secret, ServerSpec, ServerTransport},
    profile_store::validate_name,
    safe_fs,
};
use serde_json::value::RawValue;
use std::{fmt, path::Path};
use zeroize::Zeroizing;

const MAX_ARGS: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CodexResolveError {
    /// `sse` has no Codex mapping.
    Sse,
    /// A Claude `extra` payload has no Codex mapping.
    Extra,
    /// The name does not match `[A-Za-z0-9_-]{1,64}`.
    Name,
    Mcp(McpError),
}
impl From<McpError> for CodexResolveError {
    fn from(error: McpError) -> Self {
        Self::Mcp(error)
    }
}
impl fmt::Display for CodexResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sse => f.write_str("Codex does not support SSE servers. Remove the server from the profile."),
            Self::Extra => f.write_str("The server has extra options that Codex cannot take. Remove the server from the profile."),
            Self::Name => f.write_str("The server name is not allowed for Codex. Use 1 to 64 letters, digits, - or _."),
            Self::Mcp(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for CodexResolveError {}

impl McpLibrary {
    /// Validate every selected document before resolving any secret.
    pub fn resolve_codex_profile(
        &self,
        names: &[String],
        reader: &dyn SecretReader,
    ) -> Result<Vec<ServerSpec>, CodexResolveError> {
        if names.len() > super::MAX_SERVERS {
            return Err(McpError::Limit.into());
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut documents = Vec::with_capacity(names.len());
        for name in names {
            if !seen.insert(name) {
                return Err(McpError::Invalid.into());
            }
            documents.push(self.codex_document(name)?);
        }
        names
            .iter()
            .zip(documents)
            .map(|(name, document)| Self::resolve_codex_document(name, document, reader))
            .collect()
    }

    fn codex_document(&self, name: &str) -> Result<Document, CodexResolveError> {
        validate_name(name).map_err(|_| McpError::Invalid)?;
        if !codex_toml::valid_name(name) {
            return Err(CodexResolveError::Name);
        }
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
        if document.extra.is_some() {
            return Err(CodexResolveError::Extra);
        }
        if matches!(document.transport, Transport::Sse) {
            return Err(CodexResolveError::Sse);
        }
        Ok(document)
    }

    /// Native-only adapter input. Never expose this result through IPC or previews.
    pub fn resolve_codex(
        &self,
        name: &str,
        reader: &dyn SecretReader,
    ) -> Result<ServerSpec, CodexResolveError> {
        let document = self.codex_document(name)?;
        Self::resolve_codex_document(name, document, reader)
    }

    fn resolve_codex_document(
        name: &str,
        document: Document,
        reader: &dyn SecretReader,
    ) -> Result<ServerSpec, CodexResolveError> {
        let transport = match document.transport {
            Transport::Sse => return Err(CodexResolveError::Sse),
            Transport::Stdio => {
                let command = fetch(document.command.as_ref(), reader)?.ok_or(McpError::Invalid)?;
                let command = single(&command)?;
                if command.trim().is_empty() {
                    return Err(McpError::Invalid.into());
                }
                let args = match fetch(document.args.as_ref(), reader)? {
                    Some(bytes) => strings(&bytes)?,
                    None => Vec::new(),
                };
                let env = match fetch(document.env.as_ref(), reader)? {
                    Some(bytes) => pairs(&bytes)?,
                    None => Vec::new(),
                };
                ServerTransport::Stdio { command, args, env }
            }
            Transport::Http => {
                let url = fetch(document.url.as_ref(), reader)?.ok_or(McpError::Invalid)?;
                let url = single(&url)?;
                let rest = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"))
                    .ok_or(McpError::Invalid)?;
                if rest.split(['/', '?', '#']).next().is_none_or(str::is_empty)
                    || url.chars().any(char::is_whitespace)
                {
                    return Err(McpError::Invalid.into());
                }
                let headers = match fetch(document.headers.as_ref(), reader)? {
                    Some(bytes) => pairs(&bytes)?,
                    None => Vec::new(),
                };
                ServerTransport::Http { url, headers }
            }
        };
        let size = match &transport {
            ServerTransport::Stdio { command, args, env } => {
                command.len() + args.iter().map(|a| a.len()).sum::<usize>() + pairs_size(env)
            }
            ServerTransport::Http { url, headers } => url.len() + pairs_size(headers),
        };
        if size > MAX_RESOLVED_BYTES {
            return Err(McpError::Limit.into());
        }
        Ok(ServerSpec {
            name: name.to_owned(),
            transport,
        })
    }
}

fn pairs_size(pairs: &[(Secret, Secret)]) -> usize {
    pairs.iter().map(|(k, v)| k.len() + v.len()).sum()
}

fn fetch(
    reference: Option<&SecretRef>,
    reader: &dyn SecretReader,
) -> Result<Option<Zeroizing<Vec<u8>>>, McpError> {
    let Some(reference) = reference else {
        return Ok(None);
    };
    let value = reader
        .read(&reference.id)
        .map_err(|_| McpError::Unavailable)?;
    if value.len() > MAX_SECRET_BYTES {
        return Err(McpError::Limit);
    }
    Ok(Some(value))
}

fn single(bytes: &[u8]) -> Result<Secret, McpError> {
    let raw: &RawValue = serde_json::from_slice(bytes).map_err(|_| McpError::Invalid)?;
    decode_string(raw)
}

fn strings(bytes: &[u8]) -> Result<Vec<Secret>, McpError> {
    let raw: Vec<&RawValue> = serde_json::from_slice(bytes).map_err(|_| McpError::Invalid)?;
    if raw.len() > MAX_ARGS {
        return Err(McpError::Invalid);
    }
    raw.into_iter().map(decode_string).collect()
}

fn pairs(bytes: &[u8]) -> Result<Vec<(Secret, Secret)>, McpError> {
    let object: RawObject<'_> = serde_json::from_slice(bytes).map_err(|_| McpError::Invalid)?;
    object
        .0
        .into_iter()
        .map(|(key, value)| Ok((key, decode_string(value)?)))
        .collect()
}
