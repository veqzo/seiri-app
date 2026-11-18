//! Read-only status of a mixed-target group (ADR 0037) for the recovery and undo controls.
use super::{
    group::{active_group, open_stores, GroupRoots},
    ActivationError,
};
use crate::backup_crypto::Vault;
use std::{path::Path, sync::Arc};

/// What the UI needs to offer recovery, undo or the lost-key release for a group.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupStatus {
    /// A group pending pointer exists, or the pending pointer is unreadable.
    pub pending: bool,
    /// The active states of the participants name one completed group record that no
    /// release or rollback marked as not undoable.
    pub undoable: bool,
    /// That record was released after a lost backup key; it is not undoable.
    pub released: bool,
    /// A group is pending and the backup key cannot be read.
    pub release_required: bool,
}

/// Reads the group state without changing anything. Two different active groups, or none,
/// report no undo.
pub fn group_status_with_vault(
    seiri: &Path,
    roots: GroupRoots,
    vault: Arc<dyn Vault>,
) -> Result<GroupStatus, ActivationError> {
    let stores = open_stores(seiri, roots, vault)?;
    let lead = &stores[0];
    // An unreadable pointer blocks writes like a pending group, so it counts as pending.
    let pending = lead.pending_group().map_or(true, |group| group.is_some());
    if pending {
        // A failed key probe counts as unreadable; the release rechecks the key itself and
        // refuses when it is readable.
        return Ok(GroupStatus {
            pending,
            release_required: lead.backup_key_unreadable().unwrap_or(true),
            ..GroupStatus::default()
        });
    }
    let id = match active_group(&stores) {
        Ok(id) => id,
        Err(ActivationError::Conflict) => return Ok(GroupStatus::default()),
        Err(error) => return Err(error),
    };
    let flags = lead.group_record_flags(&id)?;
    Ok(GroupStatus {
        pending: false,
        undoable: flags.completed && !flags.rolled_back && !flags.released,
        released: flags.released,
        release_required: false,
    })
}
