//! Activates a `bench/fixtures/token` variant into a Claude folder with the normal
//! Seiri activation path. Used by the token benchmark (P1-AC8). Test use only:
//! `cargo run -p seiri-core --example place_fixture -- <fixture> <seiri-root> <claude-dir>`.
use seiri_core::{activation_apply, profile_store::ProfileStore};
use std::{error::Error, fs, path::Path};

fn copy_file(from: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(to.parent().ok_or("no parent")?)?;
    fs::copy(from, to)?;
    Ok(())
}

pub fn activate_fixture(fixture: &Path, seiri: &Path, claude: &Path) -> Result<(), Box<dyn Error>> {
    let library = seiri.join("library");
    copy_file(
        &fixture.join("CLAUDE.md"),
        &library.join("instructions/main.md"),
    )?;
    let (mut skills, mut agents) = (vec![], vec![]);
    if let Ok(entries) = fs::read_dir(fixture.join("skills")) {
        for entry in entries {
            let name = entry?.file_name().to_string_lossy().into_owned();
            copy_file(
                &fixture.join("skills").join(&name).join("SKILL.md"),
                &library.join("skills").join(&name).join("SKILL.md"),
            )?;
            skills.push(format!("'{name}'"));
        }
    }
    if let Ok(entries) = fs::read_dir(fixture.join("agents")) {
        for entry in entries {
            let file = entry?.file_name().to_string_lossy().into_owned();
            copy_file(
                &fixture.join("agents").join(&file),
                &library.join("agents").join(&file),
            )?;
            agents.push(format!("'{}'", file.trim_end_matches(".md")));
        }
    }
    fs::create_dir_all(seiri.join("profiles"))?;
    fs::write(
        seiri.join("profiles/fixture.toml"),
        format!(
            "name='fixture'
scope='global'
targets=['claude']
instructions='main'
skills=[{}]
agents=[{}]
",
            skills.join(","),
            agents.join(",")
        ),
    )?;
    let store = ProfileStore::new(seiri.to_path_buf());
    let draft = activation_apply::prepare(&store, seiri, claude, "fixture");
    if !draft.view.blockers.is_empty() {
        return Err(format!("activation blocked: {:?}", draft.view.blockers).into());
    }
    let plan = draft.plan.ok_or("no activation plan")?;
    plan.apply(&store, seiri, claude, true)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [fixture, seiri, claude] = args.as_slice() else {
        return Err("usage: place_fixture <fixture> <seiri-root> <claude-dir>".into());
    };
    activate_fixture(Path::new(fixture), Path::new(seiri), Path::new(claude))
}
