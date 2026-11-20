//! Fixed, explicitly scoped Codex config transactions (ADR 0030).
use super::*;

pub(super) struct CodexScope {
    path: PathBuf,
    pub(super) identity: (u64, u64),
    profile_roots: Option<CodexProfileRoots>,
    detached: Option<SkillRootBinding>,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SkillRootBinding {
    pub(crate) agents: (u64, u64),
    #[serde(deserialize_with = "deserialize_skills")]
    pub(crate) skills: Option<(u64, u64)>,
}

type PendingCodexMetadata = ((u64, u64), Option<SkillRootBinding>);

fn deserialize_skills<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<(u64, u64)>, D::Error> {
    Option::deserialize(deserializer)
}

/// Identities captured from trusted, no-follow roots for Codex profile activation.
#[derive(Clone)]
pub struct CodexProfileRoots {
    paths: [PathBuf; 5],
    identities: [(u64, u64); 5],
    skills_identity: Option<(u64, u64)>,
}

impl CodexProfileRoots {
    pub(crate) fn seiri_path(&self) -> &Path {
        &self.paths[0]
    }

    pub(crate) fn claude_identity(&self) -> (u64, u64) {
        self.identities[3]
    }

    fn binding(&self) -> SkillRootBinding {
        SkillRootBinding {
            agents: self.identities[2],
            skills: self.skills_identity,
        }
    }
    /// Rejects overlapping managed roots and any managed root equal to home.
    pub fn capture(
        seiri: &Path,
        codex: &Path,
        agents: &Path,
        claude: &Path,
        home: &Path,
    ) -> Result<Self, TransactionError> {
        let paths = [seiri, codex, agents, claude, home].map(Path::to_owned);
        let identities = Self::validate(&paths)?;
        let skills_identity = Self::skills_identity(&paths[2])?;
        Self::validate_skills_overlap(&paths, skills_identity)?;
        Ok(Self {
            paths,
            identities,
            skills_identity,
        })
    }

    /// Fail closed if a root was replaced or the root relationships changed.
    pub fn recheck(&self) -> Result<(), TransactionError> {
        let skills_identity = Self::skills_identity(&self.paths[2])?;
        if Self::validate(&self.paths)? != self.identities
            || skills_identity != self.skills_identity
        {
            return Err(TransactionError::Conflict);
        }
        Self::validate_skills_overlap(&self.paths, skills_identity)?;
        Ok(())
    }

    /// Creates the skills directory exclusively when a selected profile needs it.
    /// The caller must prepare a new plan after this operation.
    pub(crate) fn create_skills_for_profile(self) -> Result<Self, TransactionError> {
        self.recheck()?;
        if self.skills_identity.is_some() {
            return Ok(self);
        }
        let root = safe_fs::open_root(&self.paths[2]).map_err(unavailable)?;
        if folder_identity(&root).map_err(unavailable)? != self.identities[2] {
            return Err(TransactionError::Conflict);
        }
        root.create_dir("skills").map_err(unavailable)?;
        let dir = root.open_dir_nofollow("skills").map_err(unavailable)?;
        let dir = safe_fs::checked_directory(dir).map_err(unavailable)?;
        let identity = folder_identity(&dir).map_err(unavailable)?;
        if Self::validate(&self.paths)? != self.identities
            || Self::skills_identity(&self.paths[2])? != Some(identity)
        {
            return Err(TransactionError::Conflict);
        }
        Self::validate_skills_overlap(&self.paths, Some(identity))?;
        Ok(Self {
            skills_identity: Some(identity),
            ..self
        })
    }

    fn skills_identity(agents: &Path) -> Result<Option<(u64, u64)>, TransactionError> {
        let root = safe_fs::open_root(agents).map_err(unavailable)?;
        match root.symlink_metadata("skills") {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(TransactionError::Invalid),
            Ok(_) => {
                let dir = root.open_dir_nofollow("skills").map_err(unavailable)?;
                let dir = safe_fs::checked_directory(dir).map_err(unavailable)?;
                Ok(Some(folder_identity(&dir).map_err(unavailable)?))
            }
        }
    }

    fn validate_skills_overlap(
        paths: &[PathBuf; 5],
        skills: Option<(u64, u64)>,
    ) -> Result<(), TransactionError> {
        let Some(skills) = skills else {
            return Ok(());
        };
        for path in paths {
            for ancestor in path.ancestors() {
                let dir = safe_fs::open_root(ancestor).map_err(unavailable)?;
                if folder_identity(&dir).map_err(unavailable)? == skills {
                    return Err(TransactionError::Invalid);
                }
            }
        }
        Ok(())
    }

    fn validate(paths: &[PathBuf; 5]) -> Result<[(u64, u64); 5], TransactionError> {
        let [seiri, codex, agents, claude, home] = paths;
        let roots = [seiri, codex, agents, claude];
        let home = safe_fs::open_root(home).map_err(unavailable)?;
        let home_identity = folder_identity(&home).map_err(unavailable)?;
        let mut identities = [(0, 0); 5];
        for (index, path) in roots.iter().enumerate() {
            let root = safe_fs::open_root(path).map_err(unavailable)?;
            let identity = folder_identity(&root).map_err(unavailable)?;
            if identity == home_identity {
                return Err(TransactionError::Invalid);
            }
            identities[index] = identity;
        }
        identities[4] = home_identity;
        for (index, path) in roots.iter().enumerate() {
            for ancestor in path.ancestors() {
                let dir = safe_fs::open_root(ancestor).map_err(unavailable)?;
                let identity = folder_identity(&dir).map_err(unavailable)?;
                if identities[..4]
                    .iter()
                    .enumerate()
                    .any(|(other, candidate)| other != index && *candidate == identity)
                {
                    return Err(TransactionError::Invalid);
                }
            }
        }
        Ok(identities)
    }
}

impl FileTransactions {
    pub(crate) fn create_codex_skills(
        &self,
        expected_state: Option<&[u8]>,
    ) -> Result<Self, TransactionError> {
        let _lock = self.lock()?;
        if self.pending()?.is_some() {
            return Err(TransactionError::RecoveryRequired);
        }
        if self.read(&TargetFile::CodexState)?.as_deref() != expected_state {
            return Err(TransactionError::Conflict);
        }
        let roots = self
            .codex
            .as_ref()
            .and_then(|scope| scope.profile_roots.as_ref())
            .ok_or(TransactionError::Invalid)?
            .clone()
            .create_skills_for_profile()?;
        let keys = self.keys.clone().ok_or(TransactionError::Invalid)?;
        Self::open_codex_profile_with_keys(roots, keys)
    }
    /// Native trusted roots only. This does not discover or activate a profile.
    pub fn open_codex_with_keys(
        seiri_root: &Path,
        codex_root: &Path,
        keys: Arc<dyn Vault>,
    ) -> Result<Self, TransactionError> {
        let mut transactions = Self::open(seiri_root, codex_root)?;
        let identity = folder_identity(&transactions.claude).map_err(unavailable)?;
        if identity == folder_identity(&transactions.seiri).map_err(unavailable)? {
            return Err(TransactionError::Invalid);
        }
        transactions.codex = Some(CodexScope {
            path: codex_root.to_owned(),
            identity,
            profile_roots: None,
            detached: None,
        });
        transactions.keys = Some(keys);
        Ok(transactions)
    }

    /// Opens a guarded profile scope with identity-bound roots.
    pub fn open_codex_profile_with_keys(
        roots: CodexProfileRoots,
        keys: Arc<dyn Vault>,
    ) -> Result<Self, TransactionError> {
        roots.recheck()?;
        let mut transactions = Self::open_codex_with_keys(&roots.paths[0], &roots.paths[1], keys)?;
        if transactions.scope_identity() != Some(roots.identities[1]) {
            return Err(TransactionError::Conflict);
        }
        transactions
            .codex
            .as_mut()
            .ok_or(TransactionError::Invalid)?
            .profile_roots = Some(roots);
        Ok(transactions)
    }

    /// The rechecked root capture of an attached Codex profile scope.
    pub(super) fn codex_capture(&self) -> Result<Option<Capture>, TransactionError> {
        let Some(roots) = self
            .codex
            .as_ref()
            .and_then(|scope| scope.profile_roots.as_ref())
        else {
            return Ok(None);
        };
        roots.recheck()?;
        Ok(Some(Capture {
            claude: roots.identities[3],
            codex: roots.identities[1],
            agents: roots.identities[2],
            home: roots.identities[4],
        }))
    }

    pub(crate) fn skill_root_binding(&self) -> Option<SkillRootBinding> {
        let scope = self.codex.as_ref()?;
        scope
            .profile_roots
            .as_ref()
            .map(CodexProfileRoots::binding)
            .or(scope.detached)
    }

    /// A fixed state-only scope for releasing ownership when the agent root moved.
    pub(crate) fn open_detached_codex_state(
        seiri: &Path,
        claude: &Path,
        identity: (u64, u64),
        binding: SkillRootBinding,
        keys: Arc<dyn Vault>,
    ) -> Result<Self, TransactionError> {
        let mut store = Self::open_with_keys(seiri, claude, keys)?;
        store.codex = Some(CodexScope {
            path: PathBuf::new(),
            identity,
            profile_roots: None,
            detached: Some(binding),
        });
        Ok(store)
    }

    pub(super) fn detached_codex(&self) -> bool {
        self.codex
            .as_ref()
            .is_some_and(|scope| scope.detached.is_some())
    }

    pub(crate) fn pending_codex_metadata(
        &self,
    ) -> Result<Option<PendingCodexMetadata>, TransactionError> {
        let Some(pending) = self.pending()? else {
            return Ok(None);
        };
        if pending.agent != Some(TransactionAgent::Codex) {
            return Ok(None);
        }
        Ok(Some((
            pending.identity.ok_or(TransactionError::RecoveryRequired)?,
            pending.skill_root,
        )))
    }

    pub(crate) fn pending_is_state_only(&self) -> Result<bool, TransactionError> {
        if !self.detached_codex() {
            return Err(TransactionError::Invalid);
        }
        let pending = self.pending()?.ok_or(TransactionError::RecoveryRequired)?;
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        let archive = self.archive(&pending.id, false)?;
        Ok(archive
            .manifest
            .entries
            .iter()
            .all(|entry| entry.target == TargetFile::CodexState))
    }

    pub(super) fn agent(&self) -> Option<TransactionAgent> {
        self.codex
            .as_ref()
            .map(|_| TransactionAgent::Codex)
            .or_else(|| {
                self.antigravity
                    .as_ref()
                    .map(|_| TransactionAgent::Antigravity)
            })
    }

    pub(crate) fn scope_identity(&self) -> Option<(u64, u64)> {
        self.codex
            .as_ref()
            .map(|scope| scope.identity)
            .or_else(|| self.antigravity.as_ref().map(|scope| scope.identity))
            .or_else(|| self.project.as_ref().map(|scope| scope.identity))
    }

    pub(super) fn matches_pending(&self, pending: &Pending) -> bool {
        pending.agent == self.agent()
            && pending.project.as_deref() == self.project_id()
            && pending.identity == self.scope_identity()
            && pending.skill_root == self.skill_root_binding()
    }

    pub(super) fn admit_target(&self, target: &TargetFile) -> Result<(), TransactionError> {
        // The Antigravity targets belong to exactly their own scope.
        if matches!(target, TargetFile::AntigravitySkill { .. })
            && (self.antigravity.is_none() || self.detached_antigravity())
        {
            return Err(TransactionError::Invalid);
        }
        if self.antigravity.is_some() || is_antigravity_target(target) {
            return if self.antigravity.is_some()
                && is_antigravity_target(target)
                && (!self.detached_antigravity() || *target == TargetFile::AntigravityState)
            {
                Ok(())
            } else {
                Err(TransactionError::Invalid)
            };
        }
        if self.detached_codex() {
            return if *target == TargetFile::CodexState {
                Ok(())
            } else {
                Err(TransactionError::Invalid)
            };
        }
        let codex_target = matches!(
            target,
            TargetFile::CodexMcpConfig
                | TargetFile::CodexState
                | TargetFile::CodexInstructions
                | TargetFile::CodexSkill { .. }
                | TargetFile::CodexSkillLink { .. }
        );
        if self.codex.is_some() != codex_target
            || (codex_target
                && *target != TargetFile::CodexMcpConfig
                && self.skill_root_binding().is_none())
        {
            return Err(TransactionError::Invalid);
        }
        Ok(())
    }

    pub(super) fn admit_archive_target(&self, target: &TargetFile) -> Result<(), TransactionError> {
        if self.detached_antigravity() {
            return if is_antigravity_target(target) {
                Ok(())
            } else {
                Err(TransactionError::Invalid)
            };
        }
        if self.detached_codex() {
            return if matches!(
                target,
                TargetFile::CodexMcpConfig
                    | TargetFile::CodexState
                    | TargetFile::CodexInstructions
                    | TargetFile::CodexSkill { .. }
                    | TargetFile::CodexSkillLink { .. }
            ) {
                Ok(())
            } else {
                Err(TransactionError::Invalid)
            };
        }
        self.admit_target(target)
    }

    pub(super) fn validate_manifest_scope(
        &self,
        manifest: &Manifest,
        historical: bool,
    ) -> Result<(), TransactionError> {
        if self.antigravity.is_some() {
            let valid = manifest.version == 9
                && manifest.agent == Some(TransactionAgent::Antigravity)
                && manifest.identity == self.scope_identity()
                && manifest.skill_root.is_none()
                && manifest.project.is_none()
                && manifest.antigravity_skills.len() <= 512
                && manifest.antigravity_skills.keys().all(|name| crate::profile_store::validate_name(name).is_ok())
                && manifest.entries.iter().all(|entry| entry.target.path().is_ok())
                && manifest.entries.iter().all(|entry| !matches!(&entry.target, TargetFile::AntigravitySkill { name, .. } if !manifest.antigravity_skills.contains_key(name)))
                && manifest
                    .entries
                    .iter()
                    .all(|entry| is_antigravity_target(&entry.target));
            if !valid {
                return Err(TransactionError::Invalid);
            }
            if !historical && !self.detached_antigravity() {
                self.bind_antigravity_skills(&manifest.antigravity_skills)?;
            }
            return Ok(());
        }
        if !manifest.antigravity_skills.is_empty() {
            return Err(TransactionError::Invalid);
        }
        let historical_absence = if historical {
            match (
                manifest.skill_root,
                self.skill_root_binding(),
                self.codex
                    .as_ref()
                    .and_then(|scope| scope.profile_roots.as_ref()),
            ) {
                (Some(old), Some(now), Some(roots))
                    if old.agents == now.agents && old.skills.is_none() && now.skills.is_some() =>
                {
                    roots.recheck()?;
                    !manifest.entries.iter().any(|entry| {
                        matches!(
                            entry.target,
                            TargetFile::CodexSkill { .. } | TargetFile::CodexSkillLink { .. }
                        )
                    })
                }
                _ => false,
            }
        } else {
            false
        };
        let valid = if self.codex.is_some() {
            manifest.version == 8
                && manifest.agent == self.agent()
                && manifest.identity == self.scope_identity()
                && (manifest.skill_root == self.skill_root_binding() || historical_absence)
                && manifest.project.is_none()
                && (manifest.skill_root.is_some()
                    || (manifest.entries.len() == 1
                        && manifest.entries[0].target == TargetFile::CodexMcpConfig))
        } else {
            matches!(manifest.version, 1..=7)
                && manifest.agent.is_none()
                && manifest.identity.is_none()
                && manifest.skill_root.is_none()
                && (manifest.version >= 6) == manifest.project.is_some()
                && manifest.project.as_deref() == self.project_id()
        };
        if valid {
            Ok(())
        } else {
            Err(TransactionError::Invalid)
        }
    }

    fn codex_root(&self) -> Result<Dir, TransactionError> {
        let scope = self.codex.as_ref().ok_or(TransactionError::Invalid)?;
        if let Some(roots) = &scope.profile_roots {
            roots.recheck()?;
        }
        let root = safe_fs::open_root(&scope.path).map_err(unavailable)?;
        if folder_identity(&root).map_err(unavailable)? != scope.identity {
            return Err(TransactionError::Conflict);
        }
        Ok(root)
    }

    pub(crate) fn codex_override_exists(&self) -> Result<bool, TransactionError> {
        match self.codex_root()?.symlink_metadata("AGENTS.override.md") {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(unavailable(error)),
        }
    }

    fn codex_skills_path(&self) -> Result<PathBuf, TransactionError> {
        let roots = self
            .codex
            .as_ref()
            .and_then(|scope| scope.profile_roots.as_ref())
            .ok_or(TransactionError::Invalid)?;
        Ok(roots.paths[2].join("skills"))
    }

    fn codex_skills_root(&self) -> Result<Option<Dir>, TransactionError> {
        let roots = self
            .codex
            .as_ref()
            .and_then(|scope| scope.profile_roots.as_ref())
            .ok_or(TransactionError::Invalid)?;
        roots.recheck()?;
        let agents = safe_fs::open_root(&roots.paths[2]).map_err(unavailable)?;
        if folder_identity(&agents).map_err(unavailable)? != roots.identities[2] {
            return Err(TransactionError::Conflict);
        }
        let Some(identity) = roots.skills_identity else {
            return match agents.symlink_metadata("skills") {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                _ => Err(TransactionError::Conflict),
            };
        };
        let skills = agents.open_dir_nofollow("skills").map_err(unavailable)?;
        let skills = safe_fs::checked_directory(skills).map_err(unavailable)?;
        if folder_identity(&skills).map_err(unavailable)? != identity {
            return Err(TransactionError::Conflict);
        }
        Ok(Some(skills))
    }

    pub(super) fn codex_location(
        &self,
        target: &TargetFile,
    ) -> Result<Option<(Dir, PathBuf)>, TransactionError> {
        if self.detached_codex() {
            return if *target == TargetFile::CodexState {
                Ok(Some((
                    self.seiri.try_clone().map_err(unavailable)?,
                    target.path()?,
                )))
            } else {
                Err(TransactionError::Invalid)
            };
        }
        let scope = self.codex.as_ref().ok_or(TransactionError::Invalid)?;
        let roots = scope
            .profile_roots
            .as_ref()
            .ok_or(TransactionError::Invalid)?;
        roots.recheck()?;
        match target {
            TargetFile::CodexState => Ok(Some((
                self.seiri.try_clone().map_err(unavailable)?,
                target.path()?,
            ))),
            TargetFile::CodexInstructions => Ok(Some((self.codex_root()?, target.path()?))),
            TargetFile::CodexSkill { .. } | TargetFile::CodexSkillLink { .. } => {
                let path = target.path()?;
                let path = path
                    .strip_prefix("skills")
                    .map_err(|_| TransactionError::Invalid)?
                    .to_owned();
                Ok(self.codex_skills_root()?.map(|skills| (skills, path)))
            }
            _ => Err(TransactionError::Invalid),
        }
    }

    pub(super) fn read_codex_link(&self, name: &str) -> Result<Option<Vec<u8>>, TransactionError> {
        let Some(skills) = self.codex_skills_root()? else {
            return Ok(None);
        };
        self.read_link_at(&skills, name)
    }

    /// True only for a real, empty directory at `<skills>/<name>`.
    pub(crate) fn codex_skill_dir_is_empty(&self, name: &str) -> bool {
        let Ok(Some(skills)) = self.codex_skills_root() else {
            return false;
        };
        if validate_name(name).is_err() {
            return false;
        }
        let Ok(metadata) = skills.symlink_metadata(name) else {
            return false;
        };
        if !metadata.is_dir() {
            return false;
        }
        skills
            .open_dir_nofollow(name)
            .and_then(|dir| dir.entries())
            .is_ok_and(|mut entries| entries.next().is_none())
    }

    pub(super) fn write_codex_link(
        &self,
        name: &str,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
    ) -> Result<(), TransactionError> {
        let target = TargetFile::CodexSkillLink {
            name: name.to_owned(),
        };
        self.check_target(&target, expected)?;
        let Some(skills) = self.codex_skills_root()? else {
            return if bytes.is_none() {
                Ok(())
            } else {
                Err(TransactionError::Invalid)
            };
        };
        let path = self.codex_skills_path()?;
        self.write_link_at(&skills, &path, name, bytes, expected)
    }

    pub(super) fn read_codex(&self) -> Result<Option<Vec<u8>>, TransactionError> {
        let root = self.codex_root()?;
        match safe_fs::read_codex_config(&root) {
            Ok(mut bytes) => Ok(Some(std::mem::take(&mut *bytes))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                Err(TransactionError::Limit)
            }
            Err(_) => Err(TransactionError::Invalid),
        }
    }

    pub(super) fn clean_codex_temporary(&self, id: &str) -> Result<(), TransactionError> {
        let root = self.codex_root()?;
        let temporary = temporary_name(id)?;
        match root.symlink_metadata(&temporary) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(unavailable(error)),
            Ok(metadata) => {
                if !metadata.is_file()
                    || metadata.is_symlink()
                    || cap_fs_ext::MetadataExt::nlink(&metadata) != 1
                {
                    return Err(TransactionError::Invalid);
                }
                #[cfg(windows)]
                {
                    use cap_std::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        return Err(TransactionError::Invalid);
                    }
                }
                drop(self.codex_root()?);
                root.remove_file(&temporary).map_err(unavailable)
            }
        }
    }

    /// Finalized recovery may proceed only without touching a reserved entry.
    pub(super) fn ensure_codex_temporary_absent(&self, id: &str) -> Result<(), TransactionError> {
        let root = self.codex_root()?;
        let temporary = temporary_name(id)?;
        match root.symlink_metadata(&temporary) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            _ => Err(TransactionError::RecoveryRequired),
        }
    }

    pub(super) fn write_codex_with(
        &self,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
        after_flush: impl FnOnce(),
    ) -> Result<(), TransactionError> {
        let pending = self.pending()?.ok_or(TransactionError::RecoveryRequired)?;
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        self.write_codex_config(&pending.id, bytes, expected, after_flush)
    }

    /// The guarded config publication for the record `id`; the caller proves that `id`
    /// is the pending single-scope record or the pending group.
    pub(super) fn write_codex_config(
        &self,
        id: &str,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
        after_flush: impl FnOnce(),
    ) -> Result<(), TransactionError> {
        let root = self.codex_root()?;
        let Some(bytes) = bytes else {
            self.check_target(&TargetFile::CodexMcpConfig, expected)?;
            return match root.remove_file("config.toml") {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(unavailable(error)),
            };
        };
        let temporary = temporary_name(id)?;
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = root.open_with(&temporary, &options).map_err(unavailable)?;
        let result = (|| {
            file.write_all(bytes).map_err(unavailable)?;
            file.sync_all().map_err(unavailable)?;
            drop(file);
            after_flush();
            self.check_target(&TargetFile::CodexMcpConfig, expected)?;
            root.rename(&temporary, &root, "config.toml")
                .map_err(unavailable)
        })();
        let _ = root.remove_file(&temporary);
        result
    }

    /// Explicit lost-key acknowledgement. Keeps live config and the shared key marker.
    pub fn release_codex_pending(&self, acknowledge: bool) -> Result<(), TransactionError> {
        self.refuse_antigravity_state()?;
        self.release_codex_pending_coordinated(acknowledge)
    }

    pub(crate) fn release_codex_pending_coordinated(
        &self,
        acknowledge: bool,
    ) -> Result<(), TransactionError> {
        if !acknowledge || self.codex.is_none() {
            return Err(TransactionError::Invalid);
        }
        let _lock = self.lock()?;
        self.check_antigravity_state()?;
        let Some(pending) = self.pending()? else {
            return Ok(());
        };
        if !self.matches_pending(&pending) {
            return Err(TransactionError::RecoveryRequired);
        }
        let archive = self.archive(&pending.id, false)?;
        if !self.backup_key_unreadable()? {
            return Err(TransactionError::Conflict);
        }
        let completed = marker(&archive.record, "completed")?;
        if completed && marker(&archive.record, "rolled-back")? {
            return Err(TransactionError::RecoveryRequired);
        }
        if archive
            .manifest
            .entries
            .iter()
            .any(|entry| is_skill_link(&entry.target))
        {
            let (_, changes) = self
                .load_with(&pending.id, true)
                .map_err(|_| TransactionError::RecoveryRequired)?;
            self.guard_link_rollback(&changes)
                .map_err(link_recovery_error)?;
        }
        self.clean_codex_temporary(&pending.id)?;
        if !marker(&archive.record, RELEASED)? {
            if !completed {
                let (_, changes) = self
                    .load_with(&pending.id, true)
                    .map_err(|_| TransactionError::RecoveryRequired)?;
                self.rollback(&changes)
                    .map_err(|_| TransactionError::RecoveryRequired)?;
            }
            publish(&archive.record, RELEASED, b"1")?;
        }
        self.clear_pending()
    }
}

pub(super) fn is_antigravity_target(target: &TargetFile) -> bool {
    matches!(
        target,
        TargetFile::AntigravityMcpConfig
            | TargetFile::AntigravityState
            | TargetFile::AntigravityInstructions
            | TargetFile::AntigravitySkill { .. }
    )
}

fn temporary_name(id: &str) -> Result<String, TransactionError> {
    if !valid_id(id) {
        return Err(TransactionError::Invalid);
    }
    Ok(format!(".seiri-codex-{id}.tmp"))
}
