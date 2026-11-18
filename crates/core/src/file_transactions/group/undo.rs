//! Undo of a completed group (ADR 0037): a new, backed-up group transaction that restores
//! every participant's before sides, after every current target was checked against its
//! recorded after side. Nothing is replayed from a stale plan and drift is never overwritten.
use super::{
    participant::{open_group, select},
    recovery::load_participant,
    *,
};

/// One participant of the group record, as the group recorded it: `expected` holds the
/// before side and `replacement` the after side of every entry.
pub(crate) struct UndoSource<'a> {
    pub store: &'a FileTransactions,
    pub scope: Option<(u64, u64)>,
    pub skill_root: Option<SkillRootBinding>,
    pub changes: Vec<FileChange>,
}

/// Undoes the completed group `group_id` under the shared lock. `build` takes the
/// recorded sides of every participant and returns the new changes of each participant in
/// the same order; every change must expect the group's after side, which the group
/// transaction checks against the live target before it changes anything.
pub(crate) fn undo_group<E: From<TransactionError>>(
    group_id: &str,
    stores: Vec<FileTransactions>,
    new_id: String,
    build: impl for<'a> FnOnce(Vec<UndoSource<'a>>) -> Result<Vec<Vec<FileChange>>, E>,
) -> Result<TransactionRecord, E> {
    let keyed = stores
        .into_iter()
        .map(|store| Ok((GroupAgent::of(&store)?, store)))
        .collect::<Result<Vec<_>, TransactionError>>()?;
    let (agents, stores) = ordered(keyed)?;
    let _lock = stores[0].lock()?;
    let refs: Vec<&FileTransactions> = stores.iter().collect();
    let seiri = same_seiri(&refs)?;
    same_vault(&refs)?;
    // A pending record of any scope, or an unreadable pointer, blocks the undo.
    match stores[0].seiri.symlink_metadata(PENDING) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(TransactionError::RecoveryRequired.into()),
    }
    let (gdir, manifest, _) = open_group(&stores[0], group_id)?;
    if !marker(&gdir, "completed")? || marker(&gdir, "rolled-back")? || marker(&gdir, RELEASED)? {
        return Err(TransactionError::Conflict.into());
    }
    let selected = select(&stores, &agents, &manifest, seiri)?;
    let mut total = 0usize;
    let mut sources = Vec::new();
    for (index, participant) in selected.iter().zip(&manifest.participants) {
        let store = &stores[*index];
        sources.push(UndoSource {
            store,
            scope: store.scope_identity(),
            skill_root: store.skill_root_binding(),
            changes: load_participant(&gdir, store, participant, group_id, &mut total, false)?,
        });
    }
    let built = build(sources)?;
    if built.len() != selected.len() {
        return Err(TransactionError::Invalid.into());
    }
    let mut slots: Vec<Option<FileTransactions>> = stores.into_iter().map(Some).collect();
    let mut members = Vec::new();
    let mut chosen = Vec::new();
    for (index, changes) in selected.iter().zip(built) {
        let store = slots[*index].take().ok_or(TransactionError::Invalid)?;
        chosen.push(agents[*index]);
        members.push(GroupMember::new(store, changes));
    }
    apply_group_locked(new_id, &chosen, members, |_| Ok(())).map_err(Into::into)
}
