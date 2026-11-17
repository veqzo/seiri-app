//! Current-reader checks for candidate group pointers; these do not test old binaries.
use super::antigravity::{fixture, store as antigravity_store};
use super::*;

#[test]
fn candidate_pointers_block_claude_apply_and_current_scope_recovery_and_release() {
    // Verify the same Claude apply and completed-record recovery entry points
    // succeed without a malformed pointer, using an independent fixture.
    {
        let control = fixture();
        let store = control.store();
        control.file("claude/commands/keep.md", b"original");
        let record = store
            .apply(vec![control.change(
                "keep",
                Some(b"original"),
                Some(b"changed"),
            )])
            .unwrap();
        control.pending(&record.id);
        assert!(matches!(store.recover().unwrap(), Recovery::Completed(_)));
        assert!(!control.0.join("seiri/activation-pending.json").exists());
        assert_eq!(control.bytes("claude/commands/keep.md"), b"changed");
    }
    // None of these candidates is an approved future group format. Test both an
    // otherwise valid legacy pointer with an extra field and an unknown scope.
    let candidates: [&[u8]; 7] = [
        br#"{"id":"1-2-3","groupVersion":10}"#,
        br#"{"id":"1-2-3","groupVersion":10,"state":"idle"}"#,
        br#"{"id":"1-2-3","groupVersion":10,"state":"completed"}"#,
        br#"{"id":"1-2-3","group":true}"#,
        br#"{"id":"1-2-3","agent":"group"}"#,
        br#"{"id":"1-2-3","group":"#,
        &[b'x'; 513],
    ];
    for pointer in candidates {
        let f = fixture();
        let vault = Arc::new(KeyVault::default());
        let claude = FileTransactions::open_with_keys(
            &f.0.join("seiri"),
            &f.0.join("claude"),
            vault.clone(),
        )
        .unwrap();
        let codex = FileTransactions::open_codex_with_keys(
            &f.0.join("seiri"),
            &f.0.join("codex"),
            vault.clone(),
        )
        .unwrap();
        let antigravity = antigravity_store(&f, &vault);
        f.file("seiri/backup-key-in-use", b"1");
        // Without a pending pointer, release must reach marker removal. This
        // control prevents an unrelated precondition from hiding a defect.
        assert!(matches!(codex.recover().unwrap(), Recovery::NothingPending));
        assert!(matches!(
            antigravity.recover().unwrap(),
            Recovery::NothingPending
        ));
        codex.release_codex_pending(true).unwrap();
        antigravity.release_antigravity_pending(true).unwrap();
        crate::activation_apply::release_mcp_coordinated_with_vault(
            &f.0.join("seiri"),
            &f.0.join("claude"),
            &f.0.join("codex"),
            &f.0.join("agents"),
            &f.0.join("antigravity"),
            &f.0.join("home"),
            true,
            vault.clone(),
        )
        .unwrap();
        assert!(!f.0.join("seiri/backup-key-in-use").exists());
        f.file("seiri/backup-key-in-use", b"1");
        f.file("seiri/activation-pending.json", pointer);
        f.file("claude/commands/keep.md", b"original");
        f.file("codex/config.toml", b"codex original");
        f.file("antigravity/mcp_config.json", b"antigravity original");

        assert!(claude
            .apply(vec![f.change("keep", Some(b"original"), Some(b"changed"))])
            .is_err());
        assert!(claude.recover().is_err());
        assert!(codex.recover().is_err());
        assert!(antigravity.recover().is_err());
        assert!(codex.release_codex_pending(true).is_err());
        assert!(antigravity.release_antigravity_pending(true).is_err());
        assert!(crate::activation_apply::release_mcp_coordinated_with_vault(
            &f.0.join("seiri"),
            &f.0.join("claude"),
            &f.0.join("codex"),
            &f.0.join("agents"),
            &f.0.join("antigravity"),
            &f.0.join("home"),
            true,
            vault,
        )
        .is_err());

        assert_eq!(f.bytes("seiri/activation-pending.json"), pointer);
        assert_eq!(f.bytes("seiri/backup-key-in-use"), b"1");
        assert_eq!(f.bytes("claude/commands/keep.md"), b"original");
        assert_eq!(f.bytes("codex/config.toml"), b"codex original");
        assert_eq!(
            f.bytes("antigravity/mcp_config.json"),
            b"antigravity original"
        );
    }
}
