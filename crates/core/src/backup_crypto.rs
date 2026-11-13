//! Encrypted backup sides for secret-bearing agent config ([ADR 0026]).
//! XChaCha20-Poly1305 from the `chacha20poly1305` crate; no own primitives.
mod config;

pub use config::{ConfigBackupContext, ConfigBackupSide, ConfigBackupTarget};

use crate::mcp::SecretReader;
use chacha20poly1305::{
    aead::{AeadInPlace, KeyInit},
    Tag, XChaCha20Poly1305, XNonce,
};
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"SEIRI-BK1";
const NONCE: usize = 24;
const TAG: usize = 16;
/// Bytes that an encrypted side adds to its plaintext.
pub(crate) const OVERHEAD: usize = MAGIC.len() + NONCE + TAG;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BackupKeyError;

/// The one random backup key. Implementations must never log it.
pub trait BackupKeys {
    /// Returns the key. With `create`, a missing key is generated and stored first.
    fn backup_key(&self, create: bool) -> Result<Zeroizing<[u8; 32]>, BackupKeyError>;
}

/// Keyring access for MCP activation: resolve server records and hold the backup key.
pub trait Vault: SecretReader + BackupKeys + Send + Sync {}
impl<T: SecretReader + BackupKeys + Send + Sync> Vault for T {}

fn aad(id: &str, index: usize, before: bool) -> Zeroizing<Vec<u8>> {
    let side = if before { "before" } else { "after" };
    Zeroizing::new(format!("seiri-backup-v1|{id}|{index}|{side}").into_bytes())
}

/// Encrypts one side. The output buffer has its final size before plaintext enters it.
pub(crate) fn seal(
    key: &[u8; 32],
    id: &str,
    index: usize,
    before: bool,
    plaintext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, BackupKeyError> {
    let mut nonce = [0u8; NONCE];
    getrandom::fill(&mut nonce).map_err(|_| BackupKeyError)?;
    let size = plaintext
        .len()
        .checked_add(OVERHEAD)
        .ok_or(BackupKeyError)?;
    let mut output = Zeroizing::new(Vec::with_capacity(size));
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&nonce);
    output.extend_from_slice(plaintext);
    let start = MAGIC.len() + NONCE;
    let tag = XChaCha20Poly1305::new(key.into())
        .encrypt_in_place_detached(
            XNonce::from_slice(&nonce),
            &aad(id, index, before),
            &mut output[start..],
        )
        .map_err(|_| BackupKeyError)?;
    output.extend_from_slice(&tag);
    Ok(output)
}

/// Decrypts one side into a buffer of the plaintext size; a failed tag returns an error.
pub(crate) fn open(
    key: &[u8; 32],
    id: &str,
    index: usize,
    before: bool,
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, BackupKeyError> {
    if sealed.len() < OVERHEAD || !sealed.starts_with(MAGIC) {
        return Err(BackupKeyError);
    }
    let (nonce, rest) = sealed[MAGIC.len()..].split_at(NONCE);
    let (body, tag) = rest.split_at(rest.len() - TAG);
    let mut output = Zeroizing::new(body.to_vec());
    XChaCha20Poly1305::new(key.into())
        .decrypt_in_place_detached(
            XNonce::from_slice(nonce),
            &aad(id, index, before),
            output.as_mut_slice(),
            Tag::from_slice(tag),
        )
        .map_err(|_| BackupKeyError)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_envelopes_keep_their_original_aad_and_never_cross_versions() {
        let key = [7u8; 32];
        let nonce = [3u8; 24];
        let mut body = Zeroizing::new(b"legacy fake config".to_vec());
        // Independent construction of the historical format, not the legacy
        // writer's AAD helper. Keep this literal when adding future versions.
        let tag = XChaCha20Poly1305::new((&key).into())
            .encrypt_in_place_detached(
                XNonce::from_slice(&nonce),
                b"seiri-backup-v1|1-2-3|4|before",
                &mut body,
            )
            .unwrap();
        let mut fixture = b"SEIRI-BK1".to_vec();
        fixture.extend_from_slice(&nonce);
        fixture.extend_from_slice(&body);
        fixture.extend_from_slice(&tag);
        assert_eq!(
            open(&key, "1-2-3", 4, true, &fixture).unwrap().as_slice(),
            b"legacy fake config"
        );
        assert!(seal(&key, "1-2-3", 4, true, b"legacy fake config")
            .unwrap()
            .starts_with(b"SEIRI-BK1"));

        for target in [ConfigBackupTarget::ClaudeMcp, ConfigBackupTarget::CodexMcp] {
            let context = ConfigBackupContext {
                target,
                transaction: "1-2-3",
                entry_index: 4,
                side: ConfigBackupSide::Before,
            };
            assert_eq!(context.open(&key, &fixture), Err(BackupKeyError));
            let mut new_side = context.seal(&key, b"new fake config").unwrap();
            assert_eq!(open(&key, "1-2-3", 4, true, &new_side), Err(BackupKeyError));
            new_side[..9].copy_from_slice(b"SEIRI-BK1");
            assert_eq!(open(&key, "1-2-3", 4, true, &new_side), Err(BackupKeyError));
        }
    }

    #[test]
    fn sealed_sides_round_trip_and_bind_the_record_index_and_side() {
        let key = [7u8; 32];
        let sealed = seal(&key, "1-2-3", 4, true, b"{\"secret\":1}").unwrap();
        assert_eq!(sealed.len(), 12 + OVERHEAD);
        assert!(!sealed
            .windows(b"secret".len())
            .any(|part| part == b"secret"));
        assert_eq!(
            open(&key, "1-2-3", 4, true, &sealed).unwrap().as_slice(),
            b"{\"secret\":1}"
        );
        for (id, index, before) in [("1-2-4", 4, true), ("1-2-3", 5, true), ("1-2-3", 4, false)] {
            assert_eq!(open(&key, id, index, before, &sealed), Err(BackupKeyError));
        }
        assert_eq!(
            open(&[8u8; 32], "1-2-3", 4, true, &sealed),
            Err(BackupKeyError)
        );
        let mut tampered = sealed.to_vec();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert_eq!(open(&key, "1-2-3", 4, true, &tampered), Err(BackupKeyError));
        assert_eq!(open(&key, "1-2-3", 4, true, b"short"), Err(BackupKeyError));
        let other = seal(&key, "1-2-3", 4, true, b"{\"secret\":1}").unwrap();
        assert_ne!(sealed.as_slice(), other.as_slice(), "nonces must differ");
    }
}
