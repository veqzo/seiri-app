//! Agent-bound BK2 envelopes ([ADR 0029]). No file access or key lifecycle.
//! The legacy Claude BK1 path in the parent module remains unchanged.
use super::{BackupKeyError, NONCE, TAG};
use chacha20poly1305::{
    aead::{AeadInPlace, KeyInit},
    Tag, XChaCha20Poly1305, XNonce,
};
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"SEIRI-BK2";
const DOMAIN: &[u8] = b"seiri-backup-v2\0";
const HEADER: usize = MAGIC.len() + NONCE;
const OVERHEAD: usize = HEADER + TAG;

/// The expected config target, selected by a trusted native caller.
/// Tags belong to ADRs 0029 and 0032, not to paths or externally supplied routing data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigBackupTarget {
    ClaudeMcp,
    CodexMcp,
    AntigravityMcp,
}

/// The expected side of one transaction entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigBackupSide {
    Before,
    After,
}

/// Authenticated coordinates for a BK2 side. This grants no file-write authority.
/// A future transaction layer must derive these from its validated target/version
/// rules, not from unauthenticated ciphertext or an arbitrary IPC path.
#[derive(Clone, Copy)]
pub struct ConfigBackupContext<'a> {
    pub target: ConfigBackupTarget,
    pub transaction: &'a str,
    pub entry_index: usize,
    pub side: ConfigBackupSide,
}

impl ConfigBackupContext<'_> {
    /// Encrypts one side with fresh OS randomness. The key is caller-owned.
    /// No plaintext enters a buffer that can grow after the copy.
    pub fn seal(
        &self,
        key: &[u8; 32],
        plaintext: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, BackupKeyError> {
        let aad = self.aad()?;
        let size = plaintext
            .len()
            .checked_add(OVERHEAD)
            .ok_or(BackupKeyError)?;
        let mut output = buffer(size)?;
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce).map_err(|_| BackupKeyError)?;
        output.extend_from_slice(MAGIC);
        output.extend_from_slice(&nonce);
        output.extend_from_slice(plaintext);
        let tag = XChaCha20Poly1305::new(key.into())
            .encrypt_in_place_detached(XNonce::from_slice(&nonce), &aad, &mut output[HEADER..])
            .map_err(|_| BackupKeyError)?;
        output.extend_from_slice(&tag);
        Ok(output)
    }

    /// Authenticates only BK2 against this expected context, without legacy fallback.
    /// No plaintext is returned on authentication failure; the working buffer is erased.
    pub fn open(
        &self,
        key: &[u8; 32],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, BackupKeyError> {
        if sealed.len() < OVERHEAD || !sealed.starts_with(MAGIC) {
            return Err(BackupKeyError);
        }
        let aad = self.aad()?;
        let tag_start = sealed.len() - TAG;
        let mut output = buffer(tag_start - HEADER)?;
        output.extend_from_slice(&sealed[HEADER..tag_start]);
        XChaCha20Poly1305::new(key.into())
            .decrypt_in_place_detached(
                XNonce::from_slice(&sealed[MAGIC.len()..HEADER]),
                &aad,
                output.as_mut_slice(),
                Tag::from_slice(&sealed[tag_start..]),
            )
            .map_err(|_| BackupKeyError)?;
        Ok(output)
    }

    fn aad(&self) -> Result<Zeroizing<Vec<u8>>, BackupKeyError> {
        let length = u64::try_from(self.transaction.len()).map_err(|_| BackupKeyError)?;
        let index = u64::try_from(self.entry_index).map_err(|_| BackupKeyError)?;
        let size = DOMAIN
            .len()
            .checked_add(1 + 8 + 8 + 1)
            .and_then(|size| size.checked_add(self.transaction.len()))
            .ok_or(BackupKeyError)?;
        let mut bytes = buffer(size)?;
        bytes.extend_from_slice(DOMAIN);
        bytes.push(match self.target {
            ConfigBackupTarget::ClaudeMcp => 1,
            ConfigBackupTarget::CodexMcp => 2,
            ConfigBackupTarget::AntigravityMcp => 3,
        });
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(self.transaction.as_bytes());
        bytes.extend_from_slice(&index.to_le_bytes());
        bytes.push(match self.side {
            ConfigBackupSide::Before => 0,
            ConfigBackupSide::After => 1,
        });
        Ok(bytes)
    }
}

fn buffer(capacity: usize) -> Result<Zeroizing<Vec<u8>>, BackupKeyError> {
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(capacity)
        .map_err(|_| BackupKeyError)?;
    Ok(bytes)
}
