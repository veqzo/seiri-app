//! Antigravity root binding and secret-safe config snapshots (ADR 0034).
use super::*;
use crate::backup_crypto::{ConfigBackupContext, ConfigBackupSide, ConfigBackupTarget};

const CONFIG_LIMIT: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AntigravityManifest {
    version: u8,
    agent: AntigravityAgent,
    identity: (u64, u64),
    id: String,
    entries: Vec<AntigravityEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum AntigravityAgent {
    Antigravity,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AntigravityEntry {
    target: AntigravityTarget,
    before: Option<usize>,
    after: Option<usize>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum AntigravityTarget {
    AntigravityMcpConfig,
}

/// Trusted native roots. Constructing this binding does not enable file writes.
pub struct AntigravityRoots {
    paths: [PathBuf; 6],
    identities: [(u64, u64); 6],
}

impl AntigravityRoots {
    /// Captures existing, no-follow roots and rejects overlap with the config root.
    pub fn capture(
        seiri: &Path,
        antigravity: &Path,
        claude: &Path,
        codex: &Path,
        agents: &Path,
        home: &Path,
    ) -> Result<Self, TransactionError> {
        let paths = [seiri, antigravity, claude, codex, agents, home].map(Path::to_owned);
        let identities = Self::validate(&paths)?;
        Ok(Self { paths, identities })
    }

    fn validate(paths: &[PathBuf; 6]) -> Result<[(u64, u64); 6], TransactionError> {
        let mut ids = [(0, 0); 6];
        for (index, path) in paths.iter().enumerate() {
            ids[index] = folder_identity(&safe_fs::open_root(path).map_err(unavailable)?)
                .map_err(unavailable)?;
        }
        if ids[1] == ids[5] {
            return Err(TransactionError::Invalid);
        }
        for index in [0, 2, 3, 4] {
            for ancestor in paths[index].ancestors() {
                let dir = safe_fs::open_root(ancestor).map_err(unavailable)?;
                if folder_identity(&dir).map_err(unavailable)? == ids[1] {
                    return Err(TransactionError::Invalid);
                }
            }
            for ancestor in paths[1].ancestors() {
                let dir = safe_fs::open_root(ancestor).map_err(unavailable)?;
                if folder_identity(&dir).map_err(unavailable)? == ids[index] {
                    return Err(TransactionError::Invalid);
                }
            }
        }
        Ok(ids)
    }

    /// Revalidates every bound root before using a snapshot.
    pub fn recheck(&self) -> Result<(), TransactionError> {
        if Self::validate(&self.paths)? != self.identities {
            return Err(TransactionError::Conflict);
        }
        Ok(())
    }

    /// Reads only the fixed config file into a bounded zeroized buffer.
    pub fn read_config(&self) -> Result<Option<Zeroizing<Vec<u8>>>, TransactionError> {
        self.recheck()?;
        let root = safe_fs::open_root(&self.paths[1]).map_err(unavailable)?;
        if folder_identity(&root).map_err(unavailable)? != self.identities[1] {
            return Err(TransactionError::Conflict);
        }
        let bytes = match safe_fs::read_antigravity_config(&root) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                return Err(TransactionError::Limit);
            }
            Err(_) => return Err(TransactionError::Invalid),
        };
        self.recheck()?;
        Ok(bytes)
    }

    /// Authenticates and reads one side of a bound version 9 archive.
    /// This read-only operation does not authorize activation or recovery writes.
    pub fn read_archive_side(
        &self,
        id: &str,
        before: bool,
        key: &[u8; 32],
    ) -> Result<Option<Zeroizing<Vec<u8>>>, TransactionError> {
        if !valid_id(id) {
            return Err(TransactionError::Invalid);
        }
        self.recheck()?;
        let seiri = safe_fs::open_root(&self.paths[0]).map_err(unavailable)?;
        if folder_identity(&seiri).map_err(unavailable)? != self.identities[0] {
            return Err(TransactionError::Conflict);
        }
        let record = safe_fs::open_dir(&seiri, &Path::new("backups").join(id).join("activation"))
            .map_err(unavailable)?;
        let bytes = safe_fs::read(&record, Path::new("manifest.json"), MAX_MANIFEST)
            .map_err(unavailable)?;
        let manifest: AntigravityManifest =
            serde_json::from_slice(&bytes).map_err(|_| TransactionError::Invalid)?;
        if manifest.version != 9
            || !matches!(manifest.agent, AntigravityAgent::Antigravity)
            || manifest.identity != self.identities[1]
            || manifest.id != id
            || manifest.entries.len() != 1
        {
            return Err(TransactionError::Invalid);
        }
        let entry = &manifest.entries[0];
        if !matches!(entry.target, AntigravityTarget::AntigravityMcpConfig)
            || [entry.before, entry.after]
                .into_iter()
                .flatten()
                .any(|length| length > CONFIG_LIMIT)
        {
            return Err(TransactionError::Invalid);
        }
        let length = if before { entry.before } else { entry.after };
        let result = if let Some(length) = length {
            let dir = child(&record, if before { "before" } else { "after" }, false)?;
            let sealed = safe_fs::read_zeroized(&dir, Path::new("0.bin"), length + OVERHEAD)
                .map_err(unavailable)?;
            if sealed.len() != length + OVERHEAD {
                return Err(TransactionError::Invalid);
            }
            let context = ConfigBackupContext {
                target: ConfigBackupTarget::AntigravityMcp,
                transaction: id,
                entry_index: 0,
                side: if before {
                    ConfigBackupSide::Before
                } else {
                    ConfigBackupSide::After
                },
            };
            // This opens an in-memory envelope, not a filesystem path.
            let decrypt = ConfigBackupContext::open;
            let bytes = decrypt(&context, key, &sealed).map_err(|_| TransactionError::Invalid)?;
            if bytes.len() != length {
                return Err(TransactionError::Invalid);
            }
            Some(bytes)
        } else {
            None
        };
        self.recheck()?;
        Ok(result)
    }
}
