use super::*;

pub(super) fn desired_files(
    document: &ProfileDocument,
    seiri: &Path,
    scope: Scope,
) -> Result<DesiredFiles, ActivationError> {
    desired_agent_files(document, seiri, scope, AgentId::Claude)
}

/// The user-facing gate: the profile targets exactly this one agent.
pub(super) fn desired_agent_files(
    document: &ProfileDocument,
    seiri: &Path,
    scope: Scope,
    agent: AgentId,
) -> Result<DesiredFiles, ActivationError> {
    desired_agent_files_for(document, seiri, scope, agent, false)
}

/// Two or three distinct targets, the only shape a group accepts (ADR 0037).
pub(super) fn is_group_targets(targets: &[AgentId]) -> bool {
    (2..=3).contains(&targets.len())
        && targets
            .iter()
            .enumerate()
            .all(|(index, target)| !targets[..index].contains(target))
}

/// `group` swaps the single-target check for the group check and additionally blocks
/// subagents, commands and settings for every participant. Everything else is shared.
pub(super) fn desired_agent_files_for(
    document: &ProfileDocument,
    seiri: &Path,
    scope: Scope,
    agent: AgentId,
    group: bool,
) -> Result<DesiredFiles, ActivationError> {
    let profile = document.summary();
    let unsupported = if agent == AgentId::Antigravity {
        ActivationError::AntigravityUnsupported
    } else {
        ActivationError::Unsupported
    };
    let targeted = if group {
        scope == Scope::Global
            && is_group_targets(&profile.targets)
            && profile.targets.contains(&agent)
    } else {
        profile.targets == [agent]
    };
    if profile.scope != scope || !targeted || document.has_tool_rules() {
        return Err(unsupported);
    }
    if (group || agent != AgentId::Claude)
        && (!profile.agents.is_empty()
            || !profile.commands.is_empty()
            || document
                .settings_table()
                .is_some_and(|table| !table.is_empty()))
    {
        return Err(unsupported);
    }
    if profile.skills.len()
        + profile.agents.len()
        + profile.commands.len()
        + usize::from(profile.instructions.is_some())
        > 512
    {
        return Err(ActivationError::Limit);
    }
    let root = safe_fs::open_root(&seiri.join("library"));
    let mut budget = Budget::default();
    let mut desired = BTreeMap::new();
    for (kind, names, folder) in [
        (Kind::Skill, &profile.skills, "skills"),
        (Kind::Agent, &profile.agents, "agents"),
        (Kind::Command, &profile.commands, "commands"),
    ] {
        for name in names {
            let source = if kind == Kind::Skill {
                format!("{folder}/{name}")
            } else {
                format!("{folder}/{name}.md")
            };
            let files = activation::snapshot(&root, Path::new(&source), kind, &mut budget)
                .map_err(|_| ActivationError::Unavailable)?;
            for (path, bytes) in &files {
                if bytes.is_none()
                    && !files
                        .iter()
                        .any(|(file, bytes)| bytes.is_some() && file.starts_with(path))
                {
                    return Err(ActivationError::Unsupported);
                }
            }
            for (path, bytes) in files {
                let Some(bytes) = bytes else {
                    continue;
                };
                let target = match kind {
                    Kind::Skill => {
                        let name = name.clone();
                        let components = path
                            .iter()
                            .map(|part| {
                                part.to_str()
                                    .ok_or(ActivationError::Unsupported)
                                    .map(str::to_owned)
                            })
                            .collect::<Result<_, _>>()?;
                        match agent {
                            AgentId::Codex => TargetFile::CodexSkill { name, components },
                            AgentId::Antigravity => {
                                TargetFile::AntigravitySkill { name, components }
                            }
                            AgentId::Claude => TargetFile::Skill { name, components },
                        }
                    }
                    Kind::Agent => TargetFile::Agent { name: name.clone() },
                    _ => TargetFile::Command { name: name.clone() },
                };
                insert(&mut desired, target, bytes)?;
            }
        }
    }
    if let Some(name) = &profile.instructions {
        let files = activation::snapshot(
            &root,
            &Path::new("instructions").join(format!("{name}.md")),
            Kind::Instructions,
            &mut budget,
        )
        .map_err(|_| ActivationError::Unavailable)?;
        let source = files
            .into_iter()
            .next()
            .and_then(|(_, bytes)| bytes)
            .ok_or(ActivationError::Unavailable)?;
        let rendered = crate::instruction_sections::render(&source, agent)
            .map_err(|_| ActivationError::InstructionSections)?;
        insert(
            &mut desired,
            match agent {
                AgentId::Codex => TargetFile::CodexInstructions,
                AgentId::Antigravity => TargetFile::AntigravityInstructions,
                AgentId::Claude => TargetFile::Instructions,
            },
            rendered,
        )?;
    }
    Ok(desired)
}
