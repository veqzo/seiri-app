//! Pure backup-envelope checks. No files, keyring, agent process or real secrets.
use chacha20poly1305::{
    aead::{AeadInPlace, KeyInit},
    Tag, XChaCha20Poly1305, XNonce,
};
use seiri_core::backup_crypto::{
    BackupKeyError, ConfigBackupContext, ConfigBackupSide, ConfigBackupTarget,
};
use zeroize::Zeroizing;

const KEY: [u8; 32] = [7; 32];
const FAKE_CONFIG: &[u8] =
    b"# foreign comment\r\n[mcp_servers.probe.env]\r\nTOKEN = \"fake-only-value\"\r\n";

fn context() -> ConfigBackupContext<'static> {
    ConfigBackupContext {
        target: ConfigBackupTarget::CodexMcp,
        transaction: "1-2-3",
        entry_index: 4,
        side: ConfigBackupSide::Before,
    }
}

#[test]
fn all_targets_and_sides_round_trip_without_exposing_config_bytes() {
    for target in [
        ConfigBackupTarget::ClaudeMcp,
        ConfigBackupTarget::CodexMcp,
        ConfigBackupTarget::AntigravityMcp,
    ] {
        for side in [ConfigBackupSide::Before, ConfigBackupSide::After] {
            let context = ConfigBackupContext {
                target,
                side,
                ..context()
            };
            let sealed = context.seal(&KEY, FAKE_CONFIG).unwrap();
            assert!(sealed.starts_with(b"SEIRI-BK2"));
            assert_eq!(sealed.len(), 9 + 24 + FAKE_CONFIG.len() + 16);
            assert!(!sealed
                .windows(b"fake-only-value".len())
                .any(|window| window == b"fake-only-value"));
            let restored: Zeroizing<Vec<u8>> = context.open(&KEY, &sealed).unwrap();
            assert_eq!(restored.as_slice(), FAKE_CONFIG);
            assert_ne!(
                sealed.as_slice(),
                context.seal(&KEY, FAKE_CONFIG).unwrap().as_slice(),
                "each seal needs fresh OS randomness"
            );
        }
    }
}

#[test]
fn target_tags_are_mutually_authenticated() {
    let targets = [
        ConfigBackupTarget::ClaudeMcp,
        ConfigBackupTarget::CodexMcp,
        ConfigBackupTarget::AntigravityMcp,
    ];
    for source in targets {
        let sealed = ConfigBackupContext {
            target: source,
            ..context()
        }
        .seal(&KEY, FAKE_CONFIG)
        .unwrap();
        for target in targets {
            if source != target {
                assert_eq!(
                    ConfigBackupContext {
                        target,
                        ..context()
                    }
                    .open(&KEY, &sealed),
                    Err(BackupKeyError)
                );
            }
        }
    }
}

#[test]
fn each_context_coordinate_and_key_is_authenticated() {
    let expected = context();
    let sealed = expected.seal(&KEY, FAKE_CONFIG).unwrap();
    let others = [
        ConfigBackupContext {
            target: ConfigBackupTarget::ClaudeMcp,
            ..context()
        },
        ConfigBackupContext {
            transaction: "1-2-4",
            ..context()
        },
        ConfigBackupContext {
            transaction: "1-2-3|4|before",
            ..context()
        },
        ConfigBackupContext {
            entry_index: 5,
            ..context()
        },
        ConfigBackupContext {
            side: ConfigBackupSide::After,
            ..context()
        },
    ];
    for other in others {
        assert_eq!(other.open(&KEY, &sealed), Err(BackupKeyError));
    }
    assert_eq!(expected.open(&[8; 32], &sealed), Err(BackupKeyError));
}

#[test]
fn corruption_truncation_extension_and_legacy_magic_fail_closed() {
    let context = context();
    let sealed = context.seal(&KEY, FAKE_CONFIG).unwrap();
    for index in 0..sealed.len() {
        let mut corrupted = sealed.to_vec();
        corrupted[index] ^= 1;
        assert_eq!(context.open(&KEY, &corrupted), Err(BackupKeyError));
        assert_eq!(context.open(&KEY, &sealed[..index]), Err(BackupKeyError));
    }
    let mut extended = sealed.to_vec();
    extended.push(0);
    assert_eq!(context.open(&KEY, &extended), Err(BackupKeyError));
    let mut legacy = sealed.to_vec();
    legacy[..9].copy_from_slice(b"SEIRI-BK1");
    for target in [
        ConfigBackupTarget::ClaudeMcp,
        ConfigBackupTarget::CodexMcp,
        ConfigBackupTarget::AntigravityMcp,
    ] {
        assert_eq!(
            ConfigBackupContext { target, ..context }.open(&KEY, &legacy),
            Err(BackupKeyError)
        );
    }
    assert_eq!(format!("{BackupKeyError:?}"), "BackupKeyError");
}

#[test]
fn empty_and_large_payloads_and_maximum_index_round_trip() {
    let context = ConfigBackupContext {
        transaction: "",
        entry_index: usize::MAX,
        ..context()
    };
    for bytes in [Vec::new(), vec![b'x'; 1024 * 1024]] {
        let sealed = context.seal(&KEY, &bytes).unwrap();
        assert_eq!(context.open(&KEY, &sealed).unwrap().as_slice(), bytes);
    }
}

#[test]
fn envelope_interoperates_with_the_documented_binary_aad() {
    let context = ConfigBackupContext {
        target: ConfigBackupTarget::CodexMcp,
        transaction: "tx|é",
        entry_index: 0x102,
        side: ConfigBackupSide::After,
    };
    let sealed = context.seal(&KEY, FAKE_CONFIG).unwrap();
    // Independent literal for ADR 0029: domain, target, UTF-8 length and bytes,
    // little-endian index, side. Not produced by the implementation's encoder.
    let aad = b"seiri-backup-v2\0\x02\x05\0\0\0\0\0\0\0tx|\xc3\xa9\x02\x01\0\0\0\0\0\0\x01";
    let tag_start = sealed.len() - 16;
    let mut plain = Zeroizing::new(sealed[33..tag_start].to_vec());
    XChaCha20Poly1305::new((&KEY).into())
        .decrypt_in_place_detached(
            XNonce::from_slice(&sealed[9..33]),
            aad,
            &mut plain,
            Tag::from_slice(&sealed[tag_start..]),
        )
        .unwrap();
    assert_eq!(plain.as_slice(), FAKE_CONFIG);
}

#[test]
fn antigravity_envelope_uses_documented_target_tag() {
    let context = ConfigBackupContext {
        target: ConfigBackupTarget::AntigravityMcp,
        ..context()
    };
    let sealed = context.seal(&KEY, FAKE_CONFIG).unwrap();
    let aad = b"seiri-backup-v2\0\x03\x05\0\0\0\0\0\0\x001-2-3\x04\0\0\0\0\0\0\0\0";
    let tag_start = sealed.len() - 16;
    let mut plain = Zeroizing::new(sealed[33..tag_start].to_vec());
    XChaCha20Poly1305::new((&KEY).into())
        .decrypt_in_place_detached(
            XNonce::from_slice(&sealed[9..33]),
            aad,
            &mut plain,
            Tag::from_slice(&sealed[tag_start..]),
        )
        .unwrap();
    assert_eq!(plain.as_slice(), FAKE_CONFIG);
}
