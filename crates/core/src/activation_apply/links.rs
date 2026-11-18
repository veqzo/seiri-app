use super::*;

/// Resolves Seiri skill links for the preview. Other entries resolve to `None`.
pub(crate) struct SkillLinks(Option<FileTransactions>);
impl SkillLinks {
    pub(crate) fn new(seiri: &Path, claude: &Path) -> Self {
        Self(FileTransactions::open(seiri, claude).ok())
    }
    /// The snapshot id when `skills/<name>` is a Seiri link.
    pub(crate) fn snapshot(&self, name: &str) -> Option<String> {
        let bytes = self
            .0
            .as_ref()?
            .read(&TargetFile::SkillLink { name: name.into() })
            .ok()??;
        String::from_utf8(bytes).ok()
    }
}

/// Chooses link or copy per selected skill and folds linked skills into one entry.
/// The mode is sticky: a managed skill keeps its form until it leaves the profile.
pub(super) fn plan_links(
    transactions: &FileTransactions,
    seiri: &Path,
    desired: &mut DesiredFiles,
    old: &BTreeMap<String, ManagedFile>,
    mode: SkillMode,
    id: &str,
    reads: &mut usize,
) -> Result<BTreeMap<String, LinkPlan>, ActivationError> {
    let mode = effective_skill_mode(mode, cfg!(windows));
    let skills: BTreeSet<String> = desired
        .values()
        .filter_map(|file| match &file.target {
            TargetFile::Skill { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    let mut links = BTreeMap::new();
    for name in skills {
        let target = TargetFile::SkillLink { name: name.clone() };
        let link_key = key(&target)?;
        let managed_link = old.contains_key(&link_key);
        let managed_files = old
            .keys()
            .any(|path| path.starts_with(&format!("{link_key}/")));
        let linked = if managed_link {
            true
        } else {
            // A foreign folder or file at the path reads as a conflict: copy instead.
            mode == SkillMode::Link
                && !managed_files
                && matches!(transactions.read(&target), Ok(None))
        };
        if !linked {
            continue;
        }
        let files = fold_link(desired, &name, id)?;
        let mut plan = LinkPlan {
            id: id.to_owned(),
            files,
            new: true,
        };
        if managed_link {
            let current = transactions
                .read(&target)?
                .ok_or(ActivationError::Conflict)?;
            let current = String::from_utf8(current).map_err(|_| ActivationError::Unavailable)?;
            if snapshot_files(seiri, &current, &name, reads)? == plan.files {
                plan.id = current;
                plan.new = false;
                desired.remove(&link_key);
                insert(desired, target, plan.id.as_bytes().to_vec())?;
            }
        }
        links.insert(name, plan);
    }
    Ok(links)
}

/// Replaces the copied files of `name` with one link entry; returns the files, sorted.
pub(super) fn fold_link(
    desired: &mut DesiredFiles,
    name: &str,
    id: &str,
) -> Result<Vec<SkillFile>, ActivationError> {
    let target = TargetFile::SkillLink { name: name.into() };
    let link_key = key(&target)?;
    let prefix = format!("{link_key}/");
    let keys: Vec<String> = desired
        .keys()
        .filter(|path| path.starts_with(&prefix))
        .cloned()
        .collect();
    let mut files = Vec::new();
    for path in keys {
        if let Some(Desired {
            target: TargetFile::Skill { components, .. },
            bytes,
        }) = desired.remove(&path)
        {
            files.push((components, bytes));
        }
    }
    desired.remove(&link_key);
    if files.is_empty() {
        return Err(ActivationError::Unavailable);
    }
    files.sort();
    insert(desired, target, id.as_bytes().to_vec())?;
    Ok(files)
}
