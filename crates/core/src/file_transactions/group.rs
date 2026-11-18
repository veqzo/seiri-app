//! Mixed-target group journal and coordinator (ADR 0037). One group covers two or three
//! agent scopes under the shared `activation.lock`. Every target change uses the guarded
//! primitives of the single-scope transactions; this module adds the archive, the
//! pointer, the ordering and the completion marker.
use super::*;

mod participant;
mod recovery;
mod release;
mod undo;
pub use recovery::recover_group;
pub(crate) use release::release_group_pending;
pub(crate) use undo::{undo_group, UndoSource};

pub(super) const GROUP: &str = "group";
pub(super) const GROUP_VERSION: u8 = 10;
const MAX_POINTER: usize = 512;

/// Adjusts the finalized changes of a participant once its new skill directories are
/// bound (the Antigravity state records the skill identities).
pub type SkillFinalize = Box<
    dyn FnOnce(&BTreeMap<String, (u64, u64)>, &mut Vec<FileChange>) -> Result<(), TransactionError>,
>;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum GroupAgent {
    Claude,
    Codex,
    Antigravity,
}
impl GroupAgent {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }
    /// Only a global, attached scope can join a group.
    pub(super) fn of(store: &FileTransactions) -> Result<Self, TransactionError> {
        if store.project.is_some() || store.detached_codex() || store.detached_antigravity() {
            return Err(TransactionError::Invalid);
        }
        Ok(if store.codex.is_some() {
            Self::Codex
        } else if store.antigravity.is_some() {
            Self::Antigravity
        } else {
            Self::Claude
        })
    }
}

/// The group pending pointer. The `groupVersion` member is unknown to every
/// single-scope reader, which therefore fails closed on it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct GroupPointer {
    pub(super) group_version: u8,
    pub(super) id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Participant {
    pub(super) agent: GroupAgent,
    /// Identity of the scope's root folder.
    pub(super) root: (u64, u64),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) scope: Option<(u64, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) skill_root: Option<SkillRootBinding>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) antigravity_skills: BTreeMap<String, (u64, u64)>,
    pub(super) entries: Vec<Entry>,
}

/// Identities of the roots that every participant of a group shares.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Capture {
    pub(super) claude: (u64, u64),
    pub(super) codex: (u64, u64),
    pub(super) agents: (u64, u64),
    pub(super) home: (u64, u64),
}

/// The cross-participant root binding recorded in the manifest. Recovery recomputes it
/// from the opened scopes and refuses any difference.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Binding {
    pub(super) capture: Capture,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) antigravity: Option<(u64, u64)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct GroupManifest {
    pub(super) group_version: u8,
    pub(super) id: String,
    pub(super) seiri: (u64, u64),
    pub(super) roots: Binding,
    pub(super) participants: Vec<Participant>,
}

impl Participant {
    /// The single-scope view of this participant, used to reuse the scope validation
    /// and the sealed-side readers of the shipped archive.
    pub(super) fn scope_manifest(&self, store: &FileTransactions, id: &str) -> Manifest {
        Manifest {
            antigravity_skills: self.antigravity_skills.clone(),
            skill_root: self.skill_root,
            agent: store.agent(),
            identity: self.scope,
            version: match self.agent {
                GroupAgent::Claude => 5,
                GroupAgent::Codex => 8,
                GroupAgent::Antigravity => 9,
            },
            id: id.to_owned(),
            entries: self.entries.clone(),
            project: None,
        }
    }
}

/// One participant of a group: its opened scope and its planned changes.
pub struct GroupMember {
    pub(super) store: FileTransactions,
    pub(super) changes: Vec<FileChange>,
    new_skills: BTreeSet<String>,
    finalize: Option<SkillFinalize>,
}
impl GroupMember {
    pub fn new(store: FileTransactions, changes: Vec<FileChange>) -> Self {
        Self {
            store,
            changes,
            new_skills: BTreeSet::new(),
            finalize: None,
        }
    }
    /// New Antigravity skill directories to create and bind before the archive.
    pub fn with_new_skills(
        mut self,
        new_skills: BTreeSet<String>,
        finalize: SkillFinalize,
    ) -> Self {
        self.new_skills = new_skills;
        self.finalize = Some(finalize);
        self
    }
}

/// Publication steps of an apply, reported after each durable step. A test hook can
/// stop the process model there; production passes a hook that never stops.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GroupStep {
    Archive,
    Pointer,
    Mutation(usize),
    Completed,
}

enum Stop {
    /// A simulated crash: nothing is rolled back and the pointer stays.
    Crash(TransactionError),
    Failed(TransactionError),
}
impl From<TransactionError> for Stop {
    fn from(error: TransactionError) -> Self {
        Self::Failed(error)
    }
}

impl FileTransactions {
    /// Identity of the scope's root folder.
    pub(crate) fn root_identity(&self) -> Result<(u64, u64), TransactionError> {
        folder_identity(&self.claude).map_err(unavailable)
    }

    /// True when `id` names a group record (not a single-scope record).
    pub(crate) fn is_group_record(&self, id: &str) -> bool {
        valid_id(id)
            && safe_fs::open_dir(&self.seiri, &Path::new("backups").join(id).join(GROUP)).is_ok()
    }

    /// Writes one group target through the same guarded primitives as the single
    /// scopes. The config writers take the group id for their reserved temporary.
    pub(super) fn write_in_group(
        &self,
        id: &str,
        target: &TargetFile,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
    ) -> Result<(), TransactionError> {
        self.admit_target(target)?;
        match target {
            TargetFile::CodexMcpConfig => self.write_codex_config(id, bytes, expected, || {}),
            TargetFile::AntigravityMcpConfig => {
                self.write_antigravity_config(id, bytes, expected, || {})
            }
            _ if is_skill_link(target) => Err(TransactionError::Invalid),
            _ => self.write(target, bytes, expected),
        }
    }
}

/// Restores the before sides in reverse mutation order. Every target must hold its
/// recorded before or after side first; unknown bytes are never overwritten.
pub(super) fn rollback_group(
    id: &str,
    items: &[(&FileTransactions, &FileChange)],
) -> Result<(), TransactionError> {
    for (store, change) in items {
        if !known(change, &Zeroizing::new(store.read(&change.target)?)) {
            return Err(TransactionError::Conflict);
        }
    }
    for (store, change) in items.iter().rev() {
        let current = Zeroizing::new(store.read(&change.target)?);
        if *current == change.expected {
            continue;
        }
        if !known(change, &current) {
            return Err(TransactionError::Conflict);
        }
        store.write_in_group(id, &change.target, change.expected.as_deref(), &current)?;
    }
    Ok(())
}

/// Sorts the stores by agent and requires two or three distinct agents.
pub(super) fn ordered<T>(
    items: Vec<(GroupAgent, T)>,
) -> Result<(Vec<GroupAgent>, Vec<T>), TransactionError> {
    let mut items = items;
    items.sort_by_key(|(agent, _)| *agent);
    if !(2..=3).contains(&items.len()) || items.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(TransactionError::Invalid);
    }
    Ok(items.into_iter().unzip())
}

pub(super) fn same_seiri(stores: &[&FileTransactions]) -> Result<(u64, u64), TransactionError> {
    let first = folder_identity(&stores[0].seiri).map_err(unavailable)?;
    for store in stores {
        if folder_identity(&store.seiri).map_err(unavailable)? != first {
            return Err(TransactionError::Invalid);
        }
    }
    Ok(first)
}

/// Every participant must use the same vault, so one backup key seals the whole group.
pub(super) fn same_vault(stores: &[&FileTransactions]) -> Result<(), TransactionError> {
    let first = stores[0].keys.as_ref().ok_or(TransactionError::Keyring)?;
    for store in stores {
        let keys = store.keys.as_ref().ok_or(TransactionError::Keyring)?;
        if !std::ptr::addr_eq(Arc::as_ptr(first), Arc::as_ptr(keys)) {
            return Err(TransactionError::Invalid);
        }
    }
    Ok(())
}

/// Derives the one root binding of a group from its scopes (ADR 0037, non-overlap and
/// user-home exclusion over all participating roots). Every scope's own captured
/// roots are rechecked; all captures must agree, each participant must be the scope
/// the capture names, and all participating roots must be pairwise distinct.
pub(super) fn bind_roots(
    stores: &[&FileTransactions],
    agents: &[GroupAgent],
    seiri: (u64, u64),
) -> Result<Binding, TransactionError> {
    let mut capture: Option<Capture> = None;
    let mut antigravity = None;
    for (store, agent) in stores.iter().zip(agents) {
        let own = match agent {
            GroupAgent::Claude => continue,
            GroupAgent::Codex => store.codex_capture()?,
            GroupAgent::Antigravity => {
                antigravity = store.scope_identity();
                store.antigravity_capture()?
            }
        }
        .ok_or(TransactionError::Invalid)?;
        if capture.is_some_and(|known| known != own) {
            return Err(TransactionError::Invalid);
        }
        capture = Some(own);
    }
    let capture = capture.ok_or(TransactionError::Invalid)?;
    let mut roots = vec![
        seiri,
        capture.claude,
        capture.codex,
        capture.agents,
        capture.home,
    ];
    roots.extend(antigravity);
    for (index, root) in roots.iter().enumerate() {
        if roots[..index].contains(root) {
            return Err(TransactionError::Invalid);
        }
    }
    for (store, agent) in stores.iter().zip(agents) {
        let expected = match agent {
            GroupAgent::Claude => capture.claude,
            GroupAgent::Codex => capture.codex,
            GroupAgent::Antigravity => antigravity.ok_or(TransactionError::Invalid)?,
        };
        let actual = match agent {
            GroupAgent::Claude => folder_identity(&store.claude).map_err(unavailable)?,
            _ => store.scope_identity().ok_or(TransactionError::Invalid)?,
        };
        if actual != expected {
            return Err(TransactionError::Invalid);
        }
    }
    Ok(Binding {
        capture,
        antigravity,
    })
}

/// Applies the changes of every member as one recoverable group. `id` is the single
/// group id that the participants' state records already reference.
pub fn apply_group(
    id: String,
    members: Vec<GroupMember>,
) -> Result<TransactionRecord, TransactionError> {
    apply_group_with(id, members, |_| Ok(()))
}

pub(super) fn apply_group_with(
    id: String,
    members: Vec<GroupMember>,
    observe: impl FnMut(GroupStep) -> Result<(), TransactionError>,
) -> Result<TransactionRecord, TransactionError> {
    let keyed = members
        .into_iter()
        .map(|member| Ok((GroupAgent::of(&member.store)?, member)))
        .collect::<Result<Vec<_>, TransactionError>>()?;
    let (agents, members) = ordered(keyed)?;
    let _lock = members[0].store.lock()?;
    apply_group_locked(id, &agents, members, observe)
}

/// The publication and mutation of a group while the caller holds the shared lock.
/// `members` are sorted by agent, `agents` names them in the same order.
pub(super) fn apply_group_locked(
    id: String,
    agents: &[GroupAgent],
    mut members: Vec<GroupMember>,
    mut observe: impl FnMut(GroupStep) -> Result<(), TransactionError>,
) -> Result<TransactionRecord, TransactionError> {
    let stores: Vec<&FileTransactions> = members.iter().map(|m| &m.store).collect();
    let seiri = same_seiri(&stores)?;
    same_vault(&stores)?;
    let roots = bind_roots(&stores, agents, seiri)?;
    // A new group is refused while any scope, or an unreadable state, is pending.
    match members[0].store.seiri.symlink_metadata(PENDING) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(TransactionError::RecoveryRequired),
    }
    if !valid_id(&id) {
        return Err(TransactionError::Invalid);
    }
    for member in &members {
        precheck(member)?;
    }
    let mut created = Vec::new();
    let prepared = prepare(&id, &mut members, &mut created);
    if let Err(error) = prepared {
        discard(&members, &created);
        return Err(error);
    }
    let published = publish_archive(&id, seiri, roots, agents, &members);
    let gdir = match published {
        Ok(gdir) => gdir,
        Err(error) => {
            // No pointer exists yet; only the new, still empty skill directories go.
            discard(&members, &created);
            return Err(error);
        }
    };
    observe(GroupStep::Archive)?;
    let pointer = serde_json::to_vec(&GroupPointer {
        group_version: GROUP_VERSION,
        id: id.clone(),
    })
    .map_err(|_| TransactionError::Invalid)?;
    if publish(&members[0].store.seiri, PENDING, &pointer).is_err() {
        // Without a pointer nothing is pending: drop the new skill directories and
        // report a plain failure. Any other pointer state needs recovery.
        return Err(match members[0].store.seiri.symlink_metadata(PENDING) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                discard(&members, &created);
                TransactionError::Unavailable
            }
            _ => TransactionError::RecoveryRequired,
        });
    }
    observe(GroupStep::Pointer)?;
    let order: Vec<(usize, usize)> = members
        .iter()
        .enumerate()
        .flat_map(|(m, member)| (0..member.changes.len()).map(move |c| (m, c)))
        .collect();
    let result = (|| -> Result<(), Stop> {
        for member in &members {
            for change in &member.changes {
                member.store.check(change, &change.expected)?;
            }
        }
        for (step, (m, c)) in order.iter().enumerate() {
            let member = &members[*m];
            let change = &member.changes[*c];
            member.store.check(change, &change.expected)?;
            if change.expected != change.replacement {
                member.store.write_in_group(
                    &id,
                    &change.target,
                    change.replacement.as_deref(),
                    &change.expected,
                )?;
            }
            observe(GroupStep::Mutation(step)).map_err(Stop::Crash)?;
        }
        Ok(())
    })();
    let record = TransactionRecord {
        id: id.clone(),
        files: order.len(),
    };
    match result {
        Ok(()) => {
            // Once completion publication is attempted, recovery decides whether the
            // durable marker committed. Never roll back past this boundary.
            publish(&gdir, "completed", b"1").map_err(|_| TransactionError::RecoveryRequired)?;
            observe(GroupStep::Completed)?;
            members[0].store.clear_pending()?;
            Ok(record)
        }
        Err(Stop::Crash(error)) => Err(error),
        Err(Stop::Failed(error)) => {
            let items: Vec<_> = order
                .iter()
                .map(|(m, c)| (&members[*m].store, &members[*m].changes[*c]))
                .collect();
            rollback_group(&id, &items).map_err(|_| TransactionError::RecoveryRequired)?;
            publish(&gdir, "rolled-back", b"1").map_err(|_| TransactionError::RecoveryRequired)?;
            for member in &members {
                member.store.clean_temporaries(&member.changes, &id)?;
            }
            members[0].store.clear_pending()?;
            discard(&members, &created);
            Err(error)
        }
    }
}

/// Scope, target and expected-side checks of one participant, before any write.
fn precheck(member: &GroupMember) -> Result<(), TransactionError> {
    if member.changes.is_empty() {
        return Err(TransactionError::NoChanges);
    }
    validate_changes(&member.changes)?;
    member.store.check_scope(&member.changes)?;
    if member
        .changes
        .iter()
        .any(|change| is_skill_link(&change.target))
    {
        return Err(TransactionError::Invalid);
    }
    member.store.check_antigravity_changes(&member.changes)?;
    for change in &member.changes {
        member.store.check(change, &change.expected)?;
    }
    Ok(())
}

/// Creates and binds new Antigravity skill directories, then finalizes and rechecks
/// the participant changes against the bound identities.
fn prepare(
    id: &str,
    members: &mut [GroupMember],
    created: &mut Vec<(usize, Vec<String>)>,
) -> Result<(), TransactionError> {
    for (index, member) in members.iter_mut().enumerate() {
        if member.store.antigravity.is_none() {
            if !member.new_skills.is_empty() || member.finalize.is_some() {
                return Err(TransactionError::Invalid);
            }
            continue;
        }
        let names = member
            .store
            .create_antigravity_skills(id, &member.new_skills)?;
        created.push((index, names));
        let bindings = member.store.antigravity_skill_identities()?;
        if let Some(finalize) = member.finalize.take() {
            finalize(&bindings, &mut member.changes)?;
        }
        if member.changes.iter().any(|change| {
            matches!(&change.target, TargetFile::AntigravitySkill { name, .. } if !bindings.contains_key(name))
        }) {
            return Err(TransactionError::Conflict);
        }
        precheck(member)?;
    }
    if members.iter().all(|member| {
        member
            .changes
            .iter()
            .all(|change| change.expected == change.replacement)
    }) {
        return Err(TransactionError::NoChanges);
    }
    Ok(())
}

fn discard(members: &[GroupMember], created: &[(usize, Vec<String>)]) {
    for (index, names) in created {
        members[*index].store.discard_antigravity_skills(names);
    }
}

/// Publishes both sides of every participant and the manifest. The group directory
/// is exclusive, so no earlier backup can be overwritten.
fn publish_archive(
    id: &str,
    seiri: (u64, u64),
    roots: Binding,
    agents: &[GroupAgent],
    members: &[GroupMember],
) -> Result<Dir, TransactionError> {
    let lead = &members[0].store;
    let key = if members
        .iter()
        .any(|m| m.changes.iter().any(|c| c.target.encrypted()))
    {
        let keyed = members
            .iter()
            .find(|m| m.store.keys.is_some())
            .ok_or(TransactionError::Keyring)?;
        Some(keyed.store.backup_key(true)?)
    } else {
        None
    };
    let backups = child(&lead.seiri, "backups", true)?;
    backups.create_dir(id).map_err(unavailable)?;
    let record = child(&backups, id, false)?;
    record.create_dir(GROUP).map_err(unavailable)?;
    let gdir = child(&record, GROUP, false)?;
    let mut participants = Vec::new();
    for (agent, member) in agents.iter().zip(members) {
        gdir.create_dir(agent.name()).map_err(unavailable)?;
        let pdir = child(&gdir, agent.name(), false)?;
        let before = child(&pdir, "before", true)?;
        let after = child(&pdir, "after", true)?;
        for (index, change) in member.changes.iter().enumerate() {
            for (dir, side, bytes) in [
                (&before, true, &change.expected),
                (&after, false, &change.replacement),
            ] {
                if let Some(bytes) = bytes {
                    let stored = stored(key.as_deref(), id, index, side, &change.target, bytes)?;
                    publish(dir, &format!("{index}.bin"), &stored)?;
                }
            }
        }
        participants.push(Participant {
            agent: *agent,
            root: folder_identity(&member.store.claude).map_err(unavailable)?,
            scope: member.store.scope_identity(),
            skill_root: member.store.skill_root_binding(),
            antigravity_skills: member.store.antigravity_skill_identities()?,
            entries: member
                .changes
                .iter()
                .map(|change| Entry {
                    target: change.target.clone(),
                    before: change.expected.as_ref().map(Vec::len),
                    after: change.replacement.as_ref().map(Vec::len),
                })
                .collect(),
        });
    }
    let encoded = serde_json::to_vec(&GroupManifest {
        group_version: GROUP_VERSION,
        id: id.to_owned(),
        seiri,
        roots,
        participants,
    })
    .map_err(|_| TransactionError::Invalid)?;
    if encoded.len() > MAX_MANIFEST {
        return Err(TransactionError::Limit);
    }
    publish(&gdir, "manifest.json", &encoded)?;
    Ok(gdir)
}

pub(super) fn read_pointer(seiri: &Dir) -> Result<Option<GroupPointer>, TransactionError> {
    match safe_fs::read(seiri, Path::new(PENDING), MAX_POINTER) {
        Ok(bytes) => {
            let pointer: GroupPointer =
                serde_json::from_slice(&bytes).map_err(|_| TransactionError::RecoveryRequired)?;
            if pointer.group_version != GROUP_VERSION || !valid_id(&pointer.id) {
                return Err(TransactionError::RecoveryRequired);
            }
            Ok(Some(pointer))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(TransactionError::RecoveryRequired),
    }
}
