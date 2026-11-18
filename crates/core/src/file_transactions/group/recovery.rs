//! Recovery of a pending group (ADR 0037). It runs under the shared lock, validates the
//! journal against the freshly opened trusted scopes and never overwrites drift.
use super::{
    participant::{open_group, participant_scope, select},
    *,
};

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
    let (gdir, manifest, _) = open_group(lead, &pointer.id)?;
    let selected = select(&stores, &agents, &manifest, seiri)?;
    let stores: Vec<&FileTransactions> = selected.iter().map(|index| &stores[*index]).collect();
    let mut changes = Vec::new();
    let mut total = 0usize;
    for (store, participant) in stores.iter().zip(&manifest.participants) {
        changes.push(
            load_participant(&gdir, store, participant, &manifest.id, &mut total, false)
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
/// each opened under that agent's own backup context. `skip_encrypted` leaves the
/// encrypted entries out, so a lost backup key never blocks the plaintext entries.
pub(super) fn load_participant(
    gdir: &Dir,
    store: &FileTransactions,
    participant: &Participant,
    id: &str,
    total: &mut usize,
    skip_encrypted: bool,
) -> Result<Vec<FileChange>, TransactionError> {
    let archive = participant_scope(gdir, store, participant, id, total, false)?;
    let mut changes = Vec::new();
    for (index, entry) in archive.manifest.entries.iter().enumerate() {
        if skip_encrypted && entry.target.encrypted() {
            continue;
        }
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
