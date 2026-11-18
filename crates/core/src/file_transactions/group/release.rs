//! Coordinated lost-key release of a pending group (ADR 0037). It keeps the live
//! configuration of every encrypted target and rolls back only the plaintext entries.
use super::{
    participant::{open_group, select},
    recovery::load_participant,
    *,
};

/// Resolves the pending group after a lost backup key, under the shared lock. An
/// incomplete group restores the plaintext before sides of every participant after an
/// all-before check; a completed group keeps its after sides. Encrypted entries are
/// never read, decrypted or changed. The record is marked released, then the pointer
/// goes. Without a pending group it does nothing, so a repeated release is idempotent.
pub(crate) fn release_group_pending(stores: Vec<FileTransactions>) -> Result<(), TransactionError> {
    let keyed = stores
        .into_iter()
        .map(|store| Ok((GroupAgent::of(&store)?, store)))
        .collect::<Result<Vec<_>, TransactionError>>()?;
    let (agents, stores) = ordered(keyed)?;
    let lead = &stores[0];
    let _lock = lead.lock()?;
    let refs: Vec<&FileTransactions> = stores.iter().collect();
    let seiri = same_seiri(&refs)?;
    same_vault(&refs)?;
    let Some(pointer) = read_pointer(&lead.seiri)? else {
        return Ok(());
    };
    if !lead.backup_key_unreadable()? {
        return Err(TransactionError::Conflict);
    }
    let (gdir, manifest, _) = open_group(lead, &pointer.id)?;
    let selected = select(&stores, &agents, &manifest, seiri)?;
    let participants: Vec<&FileTransactions> =
        selected.iter().map(|index| &stores[*index]).collect();
    let mut changes = Vec::new();
    let mut total = 0usize;
    for (store, participant) in participants.iter().zip(&manifest.participants) {
        changes.push(
            load_participant(&gdir, store, participant, &manifest.id, &mut total, true)
                .map_err(|_| TransactionError::RecoveryRequired)?,
        );
    }
    let completed = marker(&gdir, "completed")?;
    if completed && marker(&gdir, "rolled-back")? {
        return Err(TransactionError::RecoveryRequired);
    }
    for (store, changes) in participants.iter().zip(&changes) {
        store
            .check_scope(changes)
            .map_err(|_| TransactionError::RecoveryRequired)?;
        store.clean_temporaries(changes, &manifest.id)?;
    }
    if !marker(&gdir, RELEASED)? {
        // An existing `rolled-back` marker means the rollback is not repeated.
        if !completed && !marker(&gdir, "rolled-back")? {
            let items: Vec<_> = participants
                .iter()
                .zip(&changes)
                .flat_map(|(store, changes)| changes.iter().map(move |change| (*store, change)))
                .collect();
            rollback_group(&manifest.id, &items).map_err(|_| TransactionError::RecoveryRequired)?;
            publish(&gdir, "rolled-back", b"1")?;
        }
        publish(&gdir, RELEASED, b"1")?;
    }
    lead.clear_pending()
}
