//! Atomic file helpers and the activation lock.
use super::*;

pub(super) fn child(parent: &Dir, name: &str, create: bool) -> Result<Dir, TransactionError> {
    match parent.open_dir_nofollow(name) {
        Ok(dir) => safe_fs::checked_directory(dir).map_err(unavailable),
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
            parent.create_dir(name).map_err(unavailable)?;
            safe_fs::checked_directory(parent.open_dir_nofollow(name).map_err(unavailable)?)
                .map_err(unavailable)
        }
        Err(error) => Err(unavailable(error)),
    }
}
pub(super) fn publish(dir: &Dir, name: &str, bytes: &[u8]) -> Result<(), TransactionError> {
    atomic_file(dir, name, bytes, true)
}
pub(super) fn atomic_file(
    dir: &Dir,
    name: &str,
    bytes: &[u8],
    no_clobber: bool,
) -> Result<(), TransactionError> {
    atomic_file_with(dir, name, bytes, no_clobber, || {})
}

pub(super) fn atomic_file_with(
    dir: &Dir,
    name: &str,
    bytes: &[u8],
    no_clobber: bool,
    after_publish: impl FnOnce(),
) -> Result<(), TransactionError> {
    atomic_file_guarded(dir, name, bytes, no_clobber, || Ok(()), after_publish)
}

/// Replaces or removes an agent file; `guard` rechecks the expected bytes first.
pub(super) fn replace_file(
    dir: &Dir,
    name: &str,
    bytes: Option<&[u8]>,
    guard: impl FnOnce() -> Result<(), TransactionError>,
) -> Result<(), TransactionError> {
    match bytes {
        Some(bytes) => atomic_file_guarded(dir, name, bytes, false, guard, || {}),
        None => {
            guard()?;
            match dir.remove_file(name) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(unavailable(error)),
            }
        }
    }
}

pub(super) fn atomic_file_guarded(
    dir: &Dir,
    name: &str,
    bytes: &[u8],
    no_clobber: bool,
    before_rename: impl FnOnce() -> Result<(), TransactionError>,
    after_publish: impl FnOnce(),
) -> Result<(), TransactionError> {
    // The caller holds the OS transaction lock, or owns a fresh exclusive
    // backup directory. Never create a second link to a journal file.
    if no_clobber {
        match dir.symlink_metadata(name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(TransactionError::Unavailable),
        }
    }
    let temporary = format!(".seiri-{}.tmp", unique_id());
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
    let mut file = dir.open_with(&temporary, &options).map_err(unavailable)?;
    let result = (|| {
        file.write_all(bytes).map_err(unavailable)?;
        file.sync_all().map_err(unavailable)?;
        drop(file);
        before_rename()?;
        dir.rename(&temporary, dir, name).map_err(unavailable)?;
        after_publish();
        Ok(())
    })();
    let _ = dir.remove_file(&temporary);
    result
}

/// The OS lock on `activation.lock` that serializes every activation and project-store change.
pub(crate) fn lock_seiri(seiri: &Dir) -> Result<std::fs::File, TransactionError> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = seiri
        .open_with("activation.lock", &options)
        .map_err(unavailable)?;
    let metadata = file.metadata().map_err(unavailable)?;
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
    let file = file.into_std();
    fs4::FileExt::try_lock(&file).map_err(|_| TransactionError::RecoveryRequired)?;
    Ok(file)
}
