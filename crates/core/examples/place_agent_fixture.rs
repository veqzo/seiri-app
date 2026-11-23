//! Activates a `bench/fixtures/token` variant for Codex or Antigravity with the normal
//! Seiri activation path and an in-memory backup key. Used by the owner-run token
//! benchmark (bench/token-owner-run.md). Test use only:
//! `cargo run -p seiri-core --example place_agent_fixture -- <codex|antigravity> <fixture> <seiri-root> <home>`.
use seiri_core::{
    activation_apply::{prepare_antigravity_with_vault, prepare_codex_with_vault, SkillMode},
    backup_crypto::{BackupKeyError, BackupKeys},
    file_transactions::{AntigravityRoots, CodexProfileRoots},
    mcp::{SecretCleanupError, SecretReadError, SecretReader, SecretStore, SecretWriteError},
    profile_store::ProfileStore,
};
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    path::Path,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

#[derive(Default)]
struct Vault {
    secrets: Mutex<BTreeMap<String, Vec<u8>>>,
}
impl SecretReader for Vault {
    fn read(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, SecretReadError> {
        self.secrets
            .lock()
            .map_err(|_| SecretReadError)?
            .get(id)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(SecretReadError)
    }
}
impl SecretStore for &Vault {
    fn put_new(&mut self, id: &str, bytes: &[u8]) -> Result<(), SecretWriteError> {
        self.secrets
            .lock()
            .map_err(|_| SecretWriteError::BeforeWrite)?
            .insert(id.into(), bytes.to_vec());
        Ok(())
    }
    fn delete(&mut self, id: &str) -> Result<(), SecretCleanupError> {
        self.secrets
            .lock()
            .map_err(|_| SecretCleanupError)?
            .remove(id);
        Ok(())
    }
}
impl BackupKeys for Vault {
    fn backup_key(&self, _create: bool) -> Result<Zeroizing<[u8; 32]>, BackupKeyError> {
        Ok(Zeroizing::new([3; 32]))
    }
}
fn copy_file(from: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(to.parent().ok_or("missing parent")?)?;
    fs::copy(from, to)?;
    Ok(())
}
fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [agent, fixture, seiri, home] = args.as_slice() else {
        return Err(
            "usage: place_agent_fixture <codex|antigravity> <fixture> <seiri-root> <home>".into(),
        );
    };
    if agent != "codex" && agent != "antigravity" {
        return Err("unknown agent".into());
    }
    // Root capture accepts only canonical absolute folders (temp folders can be symlinks).
    fs::create_dir_all(seiri)?;
    fs::create_dir_all(home)?;
    let (seiri, home) = (fs::canonicalize(seiri)?, fs::canonicalize(home)?);
    let (fixture, seiri, home) = (Path::new(fixture), seiri.as_path(), home.as_path());
    let library = seiri.join("library");
    copy_file(
        &fixture.join("CLAUDE.md"),
        &library.join("instructions/main.md"),
    )?;
    let mut skills = Vec::new();
    let skills_dir = fixture.join("skills");
    if skills_dir.exists() {
        for entry in fs::read_dir(skills_dir)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "invalid skill name")?;
            copy_file(
                &entry.path().join("SKILL.md"),
                &library.join("skills").join(&name).join("SKILL.md"),
            )?;
            skills.push(name);
        }
    }
    skills.sort();
    if fixture.join("agents").exists() {
        eprintln!("Fixture agents/ left out (ADR 0031 / ADR 0036).");
    }
    fs::create_dir_all(seiri.join("profiles"))?;
    let skills = skills
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(",");
    fs::write(seiri.join("profiles/fixture.toml"), format!("name='fixture'\nscope='global'\ntargets=['{agent}']\ninstructions='main'\nskills=[{skills}]\n"))?;
    let (codex, agents, claude, antigravity) = (
        home.join(".codex"),
        home.join(".agents"),
        home.join(".claude"),
        home.join(".gemini/config"),
    );
    for dir in [home, &codex, &agents, &claude, &antigravity] {
        fs::create_dir_all(dir)?;
    }
    let store = ProfileStore::new(seiri.to_path_buf());
    let vault = Arc::new(Vault::default());
    if agent == "codex" {
        let roots = CodexProfileRoots::capture(seiri, &codex, &agents, &claude, home)?;
        let draft = prepare_codex_with_vault(&store, roots, "fixture", SkillMode::Copy, vault);
        if !draft.view.blockers.is_empty() {
            return Err(format!("activation blocked: {:?}", draft.view.blockers).into());
        }
        draft
            .plan
            .ok_or("no activation plan")?
            .apply(&store, true)?;
    } else {
        let roots = AntigravityRoots::capture(seiri, &antigravity, &claude, &codex, &agents, home)?;
        let draft =
            prepare_antigravity_with_vault(&store, roots, "fixture", SkillMode::Copy, vault);
        if !draft.view.blockers.is_empty() {
            return Err(format!("activation blocked: {:?}", draft.view.blockers).into());
        }
        draft
            .plan
            .ok_or("no activation plan")?
            .apply(&store, true)?;
    }
    Ok(())
}
