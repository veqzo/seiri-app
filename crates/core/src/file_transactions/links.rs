//! Skill link targets and read-only snapshots of the Claude scope (ADR 0024).
use super::*;

impl FileTransactions {
    pub(super) fn read_link(&self, name: &str) -> Result<Option<Vec<u8>>, TransactionError> {
        match self.claude.open_dir_nofollow("skills") {
            Ok(dir) => {
                self.read_link_at(&safe_fs::checked_directory(dir).map_err(unavailable)?, name)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(unavailable(error)),
        }
    }
    pub(super) fn read_link_at(
        &self,
        skills: &Dir,
        name: &str,
    ) -> Result<Option<Vec<u8>>, TransactionError> {
        validate_name(name).map_err(|_| TransactionError::Invalid)?;
        match skill_link::inspect_at(skills, name).map_err(unavailable)? {
            LinkState::Missing => Ok(None),
            LinkState::Other => Err(TransactionError::Conflict),
            LinkState::Link(target) => self
                .linked_id(&target, name)
                .map(|id| Some(id.into_bytes()))
                .ok_or(TransactionError::Conflict),
        }
    }
    /// The snapshot id when `target` is `<active>/<id>/skills/<name>`.
    pub(super) fn linked_id(&self, target: &Path, name: &str) -> Option<String> {
        let rest = plain(target).strip_prefix(&self.active).ok()?.to_owned();
        let parts = rest
            .iter()
            .map(|part| part.to_str())
            .collect::<Option<Vec<_>>>()?;
        match parts.as_slice() {
            [id, "skills", linked] if valid_id(id) && *linked == name => Some((*id).to_owned()),
            _ => None,
        }
    }
    pub(super) fn write_link(
        &self,
        name: &str,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
    ) -> Result<(), TransactionError> {
        let skills = match child(&self.claude, "skills", bytes.is_some()) {
            Ok(skills) => skills,
            // A missing folder holds no link; the expected state must be absent too.
            Err(TransactionError::Unavailable) if bytes.is_none() && expected.is_none() => {
                return Ok(())
            }
            Err(error) => return Err(error),
        };
        self.write_link_at(&skills, &self.claude_skills, name, bytes, expected)
    }
    /// Moves the link from `expected` to `bytes` (snapshot ids) inside the verified
    /// `skills` handle. Only a Seiri link is ever removed. When the new link cannot be
    /// created, the old one is restored; if that fails too, recovery is required.
    pub(super) fn write_link_at(
        &self,
        skills: &Dir,
        skills_path: &Path,
        name: &str,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
    ) -> Result<(), TransactionError> {
        if self.read_link_at(skills, name)? != *expected {
            return Err(TransactionError::Conflict);
        }
        if bytes == expected.as_deref() {
            return Ok(());
        }
        let wanted = bytes
            .map(|bytes| snapshot_id(bytes).ok_or(TransactionError::Invalid))
            .transpose()?;
        if let Some(id) = wanted {
            self.check_snapshot(id, name)?;
        }
        let old = expected
            .as_deref()
            .map(|bytes| snapshot_id(bytes).ok_or(TransactionError::Invalid))
            .transpose()?;
        if let Some(id) = old {
            skill_link::remove_at(skills, name, &self.link_target(id, name))
                .map_err(|_| TransactionError::Conflict)?;
        }
        let Some(id) = wanted else {
            return Ok(());
        };
        if skill_link::create_at(skills, skills_path, name, &self.link_target(id, name)).is_err() {
            if let Some(id) = old {
                if skill_link::create_at(skills, skills_path, name, &self.link_target(id, name))
                    .is_err()
                {
                    return Err(TransactionError::RecoveryRequired);
                }
            }
            return Err(TransactionError::Unavailable);
        }
        Ok(())
    }
    fn link_target(&self, id: &str, name: &str) -> PathBuf {
        self.active.join(id).join("skills").join(name)
    }
    /// The snapshot must exist as a real folder before a link may point at it.
    fn check_snapshot(&self, id: &str, name: &str) -> Result<(), TransactionError> {
        let active = child(&self.seiri, "active", false).map_err(|_| TransactionError::Conflict)?;
        let id = child(&active, id, false).map_err(|_| TransactionError::Conflict)?;
        let skills = child(&id, "skills", false).map_err(|_| TransactionError::Conflict)?;
        child(&skills, name, false)
            .map(drop)
            .map_err(|_| TransactionError::Conflict)
    }
    /// Writes a new read-only skill snapshot below `~/.seiri/active/<id>/skills/<name>/`.
    pub(crate) fn write_snapshot(
        &self,
        id: &str,
        name: &str,
        files: &[(Vec<String>, Vec<u8>)],
    ) -> Result<(), TransactionError> {
        if !valid_id(id) || files.is_empty() {
            return Err(TransactionError::Invalid);
        }
        let mut paths = Vec::new();
        for (components, bytes) in files {
            let target = TargetFile::Skill {
                name: name.to_owned(),
                components: components.clone(),
            };
            paths.push(target.path()?);
            if bytes.len() > target.limit() {
                return Err(TransactionError::Limit);
            }
        }
        validate_paths(&paths)?;
        let skills = child(
            &child(&child(&self.seiri, "active", true)?, id, true)?,
            "skills",
            true,
        )?;
        // Exclusive: an existing snapshot is never overwritten.
        skills.create_dir(name).map_err(unavailable)?;
        let root = child(&skills, name, false)?;
        for (components, bytes) in files {
            let (file, folders) = components.split_last().ok_or(TransactionError::Invalid)?;
            let mut dir = root.try_clone().map_err(unavailable)?;
            for folder in folders {
                dir = child(&dir, folder, true)?;
            }
            publish(&dir, file, bytes)?;
            let mut permissions = dir.metadata(file).map_err(unavailable)?.permissions();
            permissions.set_readonly(true);
            dir.set_permissions(file, permissions)
                .map_err(unavailable)?;
        }
        Ok(())
    }
}
