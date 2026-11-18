//! Recovery of a pending group (ADR 0037). It runs under the shared lock, validates the
//! journal against the freshly opened trusted scopes and never overwrites drift.
use super::*;

fn required<E>(_: E) -> TransactionError {
    TransactionError::RecoveryRequired
}

/// Recovers the pending group with the opened scopes of its participants. The caller may
/// open more scopes than the group used; only the journal's participants are touched. A
/// pointer of any other format, or a journal that does not match the scopes, is left in
/// place.
pub fn recover_group(stores: Vec<FileTransactions>) -> Result<Recovery, TransactionError> {
    let keyed = stores
        .into_iter()
        .map(|store| Ok((GroupAgent::of(&store)?, store)))
        .collect::<Result<Vec<_>, TransactionError>>()?;
    let (agents, stores) = ordered(keyed)?;
    let lead = &stores[0];
    let _lock = lead.lock()?;
    let seiri = same_seiri(&stores.iter().collect::<Vec<_>>())?;
    same_vault(&stores.iter().collect::<Vec<_>>())?;
    let Some(pointer) = read_pointer(&lead.seiri)? else {
        return Ok(Recovery::NothingPending);
    };
    let gdir = safe_fs::open_dir(
        &lead.seiri,
        &Path::new("backups").join(&pointer.id).join(GROUP),
    )
    .map_err(required)?;
    let bytes = safe_fs::read(&gdir, Path::new("manifest.json"), MAX_MANIFEST).map_err(required)?;
    let manifest: GroupManifest = serde_json::from_slice(&bytes).map_err(required)?;
    if manifest.group_version != GROUP_VERSION
        || manifest.id != pointer.id
        || manifest.seiri != seiri
    {
        return Err(TransactionError::RecoveryRequired);
    }
    // Agents are sorted, so the journal's participants must select strictly rising scopes.
    let mut selected = Vec::new();
    for participant in &manifest.participants {
        selected.push(
            agents
                .iter()
                .position(|agent| *agent == participant.agent)
                .ok_or(TransactionError::RecoveryRequired)?,
        );
    }
    if selected.len() < 2 || !selected.windows(2).all(|pair| pair[0] < pair[1]) {
        return Err(TransactionError::RecoveryRequired);
    }
    let stores: Vec<&FileTransactions> = selected.iter().map(|index| &stores[*index]).collect();
    let selected_agents: Vec<GroupAgent> = manifest.participants.iter().map(|p| p.agent).collect();
    if bind_roots(&stores, &selected_agents, seiri).map_err(required)? != manifest.roots {
        return Err(TransactionError::RecoveryRequired);
    }
    let mut changes = Vec::new();
    let mut total = 0usize;
    for (store, participant) in stores.iter().zip(&manifest.participants) {
        changes.push(
            load_participant(&gdir, store, participant, &manifest.id, &mut total)
                .map_err(|_| TransactionError::RecoveryRequired)?,
        );
    }
    let completed = marker(&gdir, "completed")?;
    let rolled_back = marker(&gdir, "rolled-back")?;
    if completed && rolled_back {
        return Err(TransactionError::RecoveryRequired);
    }
    for (store, changes) in stores.iter().zip(&changes) {
        store.check_scope(changes).map_err(required)?;
        // A crash can leave an exclusive reserved temporary behind.
        store.clean_temporaries(changes, &manifest.id)?;
    }
    let record = TransactionRecord {
        id: manifest.id.clone(),
        files: changes.iter().map(Vec::len).sum(),
    };
    if completed {
        lead.clear_pending()?;
        return Ok(Recovery::Completed(record));
    }
    let items: Vec<_> = stores
        .iter()
        .zip(&changes)
        .flat_map(|(store, changes)| changes.iter().map(move |change| (*store, change)))
        .collect();
    rollback_group(&manifest.id, &items).map_err(required)?;
    if !rolled_back {
        publish(&gdir, "rolled-back", b"1").map_err(required)?;
    }
    lead.clear_pending()?;
    Ok(Recovery::RolledBack(record))
}

/// Validates one participant against its scope and reads both sides of every entry,
/// each opened under that agent's own backup context.
fn load_participant(
    gdir: &Dir,
    store: &FileTransactions,
    participant: &Participant,
    id: &str,
    total: &mut usize,
) -> Result<Vec<FileChange>, TransactionError> {
    let agent = participant.agent;
    if GroupAgent::of(store)? != agent
        || participant.root != folder_identity(&store.claude).map_err(unavailable)?
        || participant.entries.is_empty()
        || participant.entries.len() > MAX_FILES
    {
        return Err(TransactionError::Invalid);
    }
    let manifest = participant.scope_manifest(store, id);
    store.validate_manifest_scope(&manifest, false)?;
    if store.antigravity_skill_identities()? != participant.antigravity_skills {
        return Err(TransactionError::Conflict);
    }
    let mut paths = Vec::new();
    for entry in &participant.entries {
        store.admit_archive_target(&entry.target)?;
        if is_skill_link(&entry.target) {
            return Err(TransactionError::Invalid);
        }
        paths.push(entry.target.path()?);
        for len in [entry.before, entry.after].into_iter().flatten() {
            if len > entry.target.limit() {
                return Err(TransactionError::Limit);
            }
            *total = total.checked_add(len).ok_or(TransactionError::Limit)?;
            if *total > MAX_BYTES {
                return Err(TransactionError::Limit);
            }
        }
    }
    validate_paths(&paths)?;
    let archive = TransactionArchive {
        id: id.to_owned(),
        record: child(gdir, agent.name(), false)?,
        manifest,
        manifest_bytes: 0,
        keys: store.keys.clone(),
        state_only: false,
        key: std::cell::OnceCell::new(),
    };
    let mut changes = Vec::new();
    for (index, entry) in archive.manifest.entries.iter().enumerate() {
        let mut change = FileChange {
            target: entry.target.clone(),
            expected: archive.side(index, true, &entry.target)?,
            replacement: None,
        };
        // FileChange zeroizes the first side if reading the second side fails.
        change.replacement = archive.side(index, false, &entry.target)?;
        changes.push(change);
    }
    Ok(changes)
}
