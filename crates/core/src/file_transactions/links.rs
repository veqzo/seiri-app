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
        let skills = child(&self.claude, "skills", bytes.is_some())?;
        self.write_link_at(&skills, name, bytes, expected)
    }
    pub(super) fn write_link_at(
        &self,
        skills: &Dir,
        name: &str,
        bytes: Option<&[u8]>,
        expected: &Option<Vec<u8>>,
    ) -> Result<(), TransactionError> {
        let id = bytes
            .map(|bytes| snapshot_id(bytes).ok_or(TransactionError::Invalid))
            .transpose()?;
        let snapshot = Path::new("skills").join(name);
        if let Some(id) = id {
            // The snapshot must exist as a real folder before the old link goes.
            safe_fs::open_dir(&self.seiri, &Path::new("active").join(id).join(&snapshot))
                .map_err(unavailable)?;
        }
        if self.read_link_at(skills, name)? != *expected {
            return Err(TransactionError::Conflict);
        }
        match skill_link::inspect_at(skills, name).map_err(unavailable)? {
            LinkState::Link(_) => skill_link::remove_at(skills, name).map_err(unavailable)?,
            LinkState::Missing => {}
            LinkState::Other => return Err(TransactionError::Conflict),
        }
        if let Some(id) = id {
            skill_link::create_at(skills, name, &self.active.join(id).join(&snapshot))
                .map_err(unavailable)?;
        }
        Ok(())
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
