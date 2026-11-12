//! Seiri-owned skill directory links: a junction on Windows, a directory symlink elsewhere.
//! Callers pass absolute paths below trusted roots after a no-follow check of the parent.
use std::{
    io,
    path::{Path, PathBuf},
};

pub(crate) enum LinkState {
    Missing,
    Link(PathBuf),
    /// A real folder, a file or a link type that Seiri does not create.
    Other,
}

pub(crate) fn inspect(path: &Path) -> io::Result<LinkState> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(LinkState::Missing),
        Err(error) => return Err(error),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT and FILE_ATTRIBUTE_DIRECTORY. `is_dir` is false
        // for any reparse point, so the attribute is checked directly.
        const LINKED_DIR: u32 = 0x400 | 0x10;
        if metadata.file_attributes() & LINKED_DIR != LINKED_DIR {
            return Ok(LinkState::Other);
        }
        // Only mount-point reparse data (a junction) has a readable target here.
        match junction::get_target(path) {
            Ok(target) => Ok(LinkState::Link(target)),
            Err(_) => Ok(LinkState::Other),
        }
    }
    #[cfg(not(windows))]
    {
        if !metadata.file_type().is_symlink() {
            return Ok(LinkState::Other);
        }
        std::fs::read_link(path).map(LinkState::Link)
    }
}

pub(crate) fn create(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        junction::create(target, link).inspect_err(|error| {
            // The crate creates the folder before it sets the reparse data.
            // Remove only its own empty leftover folder; keep the original error.
            // `AlreadyExists` means another process owns the folder.
            if error.kind() != io::ErrorKind::AlreadyExists
                && matches!(inspect(link), Ok(LinkState::Other))
            {
                let _ = std::fs::remove_dir(link);
            }
        })
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link)
    }
}

/// Removes the link itself. The target folder and its files stay.
pub(crate) fn remove(link: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        std::fs::remove_dir(link)
    }
    #[cfg(not(windows))]
    {
        std::fs::remove_file(link)
    }
}
