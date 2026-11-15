//! Apply the synthetic Codex benchmark fixture without accessing a keyring.
use seiri_core::{
    activation_apply::{prepare_codex_with_vault, SkillMode},
    backup_crypto::{BackupKeyError, BackupKeys},
    file_transactions::CodexProfileRoots,
    mcp::{SecretCleanupError, SecretReadError, SecretReader, SecretStore, SecretWriteError},
    profile_store::ProfileStore,
};
use std::{error::Error, fs, path::PathBuf, sync::Arc};
use zeroize::Zeroizing;

struct FixtureVault;
impl SecretReader for FixtureVault {
    fn read(&self, _: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        Err(SecretReadError)
    }
}
impl SecretStore for &FixtureVault {
    fn put_new(&mut self, _: &str, _: &[u8]) -> Result<(), SecretWriteError> {
        Err(SecretWriteError::BeforeWrite)
    }
    fn delete(&mut self, _: &str) -> Result<(), SecretCleanupError> {
        Err(SecretCleanupError)
    }
}
impl BackupKeys for FixtureVault {
    fn backup_key(&self, create: bool) -> Result<Zeroizing<[u8; 32]>, BackupKeyError> {
        if create {
            Ok(Zeroizing::new([3; 32]))
        } else {
            Err(BackupKeyError)
        }
    }
}
fn main() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(std::env::args_os().nth(1).ok_or("missing fixture root")?);
    let seiri = root.join("seiri");
    let codex = root.join("home/.codex");
    let agents = root.join("home/.agents");
    let claude = root.join("claude");
    let home = root.join("home");
    let library = seiri.join("library");
    fs::create_dir_all(library.join("instructions"))?;
    fs::create_dir_all(library.join("skills/fixture"))?;
    fs::create_dir_all(seiri.join("profiles"))?;
    fs::copy(
        root.join("fixture/AGENTS.md"),
        library.join("instructions/main.md"),
    )?;
    fs::copy(
        root.join("fixture/SKILL.md"),
        library.join("skills/fixture/SKILL.md"),
    )?;
    fs::write(seiri.join("profiles/fixture.toml"), "name='fixture'\nscope='global'\ntargets=['codex']\ninstructions='main'\nskills=['fixture']\n")?;
    let roots = CodexProfileRoots::capture(&seiri, &codex, &agents, &claude, &home)?;
    let store = ProfileStore::new(seiri);
    let draft = prepare_codex_with_vault(
        &store,
        roots,
        "fixture",
        SkillMode::Copy,
        Arc::new(FixtureVault),
    );
    if !draft.view.blockers.is_empty() {
        return Err("fixture activation blocked".into());
    }
    draft
        .plan
        .ok_or("no activation plan")?
        .apply(&store, true)?;
    Ok(())
}
