//! The participant view of a group record (ADR 0037): one scope reads its own sides of a
//! completed group under its own backup context, validated like a recovery participant.
use super::*;

fn required<E>(_: E) -> TransactionError {
    TransactionError::RecoveryRequired
}

/// Opens the group directory of `id` and its manifest, which must belong to this Seiri
/// root. Returns the directory, the manifest and the manifest size.
pub(super) fn open_group(
    store: &FileTransactions,
    id: &str,
) -> Result<(Dir, GroupManifest, usize), TransactionError> {
    if !valid_id(id) {
        return Err(TransactionError::Invalid);
    }
    let gdir = safe_fs::open_dir(&store.seiri, &Path::new("backups").join(id).join(GROUP))
        .map_err(required)?;
    let bytes = safe_fs::read(&gdir, Path::new("manifest.json"), MAX_MANIFEST).map_err(required)?;
    let manifest: GroupManifest = serde_json::from_slice(&bytes).map_err(required)?;
    let seiri = folder_identity(&store.seiri).map_err(unavailable)?;
    if manifest.group_version != GROUP_VERSION || manifest.id != id || manifest.seiri != seiri {
        return Err(TransactionError::RecoveryRequired);
    }
    Ok((gdir, manifest, bytes.len()))
}

/// Maps the journal's participants to the opened scopes. Agents are sorted, so the
/// participants must select strictly rising scopes whose roots match the recorded binding.
pub(super) fn select(
    stores: &[FileTransactions],
    agents: &[GroupAgent],
    manifest: &GroupManifest,
    seiri: (u64, u64),
) -> Result<Vec<usize>, TransactionError> {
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
    let refs: Vec<&FileTransactions> = selected.iter().map(|index| &stores[*index]).collect();
    let names: Vec<GroupAgent> = manifest.participants.iter().map(|p| p.agent).collect();
    if bind_roots(&refs, &names, seiri).map_err(required)? != manifest.roots {
        return Err(TransactionError::RecoveryRequired);
    }
    Ok(selected)
}

/// Validates one participant against its scope and returns its archive view. A recovery
/// or an undo (`historical` false) needs the attached scope with its recorded root and
/// skill bindings; a historical read also accepts the state-only scopes of a release.
pub(super) fn participant_scope(
    gdir: &Dir,
    store: &FileTransactions,
    participant: &Participant,
    id: &str,
    total: &mut usize,
    historical: bool,
) -> Result<TransactionArchive, TransactionError> {
    let agent = participant.agent;
    let detached = store.detached_codex() || store.detached_antigravity();
    if !historical {
        GroupAgent::of(store)?;
    }
    if store.group_agent()? != agent
        || (!detached && participant.root != folder_identity(&store.claude).map_err(unavailable)?)
        || participant.entries.is_empty()
        || participant.entries.len() > MAX_FILES
    {
        return Err(TransactionError::Invalid);
    }
    let manifest = participant.scope_manifest(store, id);
    store.validate_manifest_scope(&manifest, historical)?;
    if !historical && store.antigravity_skill_identities()? != participant.antigravity_skills {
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
    Ok(TransactionArchive {
        id: id.to_owned(),
        record: child(gdir, agent.name(), false)?,
        manifest,
        manifest_bytes: 0,
        keys: store.keys.clone(),
        state_only: detached,
        key: std::cell::OnceCell::new(),
    })
}

impl FileTransactions {
    /// The agent of this scope in a group. Unlike [`GroupAgent::of`] it accepts the
    /// state-only scopes of a release; a project scope never joins a group.
    pub(super) fn group_agent(&self) -> Result<GroupAgent, TransactionError> {
        if self.project.is_some() {
            return Err(TransactionError::Invalid);
        }
        Ok(if self.codex.is_some() {
            GroupAgent::Codex
        } else if self.antigravity.is_some() {
            GroupAgent::Antigravity
        } else {
            GroupAgent::Claude
        })
    }

    /// This scope's sides of a completed, not rolled-back group record. A released
    /// record stays readable, because the state still verifies its files against it.
    pub(crate) fn participant_archive(
        &self,
        id: &str,
    ) -> Result<TransactionArchive, TransactionError> {
        let (gdir, manifest, length) = open_group(self, id)?;
        if !marker(&gdir, "completed")? || marker(&gdir, "rolled-back")? {
            return Err(TransactionError::Invalid);
        }
        let agent = self.group_agent()?;
        let participant = manifest
            .participants
            .iter()
            .find(|participant| participant.agent == agent)
            .ok_or(TransactionError::Invalid)?;
        let mut archive = participant_scope(&gdir, self, participant, id, &mut 0, true)?;
        archive.manifest_bytes = length;
        Ok(archive)
    }

    /// A completed single-scope record, or this scope's part of a completed group record.
    pub(crate) fn committed_or_participant(
        &self,
        id: &str,
    ) -> Result<TransactionArchive, TransactionError> {
        match self.committed_archive(id) {
            Err(_) if self.is_group_record(id) => self.participant_archive(id),
            other => other,
        }
    }

    /// The id of the pending group, if the pending pointer is a group pointer. A pointer
    /// of another format is not a group; a group pointer that does not parse blocks.
    pub(crate) fn pending_group(&self) -> Result<Option<String>, TransactionError> {
        let bytes = match safe_fs::read(&self.seiri, Path::new(PENDING), MAX_POINTER) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(TransactionError::RecoveryRequired),
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(required)?;
        if value.get("groupVersion").is_none() {
            return Ok(None);
        }
        Ok(read_pointer(&self.seiri)?.map(|pointer| pointer.id))
    }

    /// The completion markers of a group record, for a read-only status. A released or
    /// rolled-back record is not undoable.
    pub(crate) fn group_record_flags(
        &self,
        id: &str,
    ) -> Result<GroupRecordFlags, TransactionError> {
        let (gdir, _, _) = open_group(self, id)?;
        Ok(GroupRecordFlags {
            completed: marker(&gdir, "completed")?,
            rolled_back: marker(&gdir, "rolled-back")?,
            released: marker(&gdir, RELEASED)?,
        })
    }

    /// Marks a group record released, so no undo can restore MCP ownership that points
    /// to unreadable sides. Repeating it changes nothing.
    pub(crate) fn mark_group_released(&self, id: &str) -> Result<(), TransactionError> {
        let _lock = self.lock()?;
        if !self.backup_key_unreadable()? {
            return Err(TransactionError::Conflict);
        }
        let (gdir, _, _) = open_group(self, id)?;
        if !marker(&gdir, RELEASED)? {
            publish(&gdir, RELEASED, b"1")?;
        }
        Ok(())
    }
}

/// Which markers a group record carries.
#[derive(Clone, Copy)]
pub(crate) struct GroupRecordFlags {
    pub completed: bool,
    pub rolled_back: bool,
    pub released: bool,
}
