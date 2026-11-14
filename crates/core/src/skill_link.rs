//! Skill links accessed relative to an already verified directory handle.
use cap_std::fs::Dir;
use std::{
    io,
    path::{Path, PathBuf},
};

pub(crate) enum LinkState {
    Missing,
    Link(PathBuf),
    Other,
}

#[cfg(not(windows))]
pub(crate) fn inspect_at(parent: &Dir, name: &str) -> io::Result<LinkState> {
    let metadata = match parent.symlink_metadata(name) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(LinkState::Missing),
        Err(error) => return Err(error),
    };
    if !metadata.file_type().is_symlink() {
        return Ok(LinkState::Other);
    }
    parent.read_link_contents(name).map(LinkState::Link)
}

#[cfg(not(windows))]
pub(crate) fn create_at(parent: &Dir, name: &str, target: &Path) -> io::Result<()> {
    parent.symlink_contents(target, name)
}

#[cfg(not(windows))]
pub(crate) fn remove_at(parent: &Dir, name: &str) -> io::Result<()> {
    parent.remove_file(name)
}

// Junction's path-only API cannot preserve the checked parent identity.
#[cfg(windows)]
pub(crate) fn inspect_at(parent: &Dir, name: &str) -> io::Result<LinkState> {
    match parent.symlink_metadata(name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(LinkState::Missing),
        Err(error) => Err(error),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Junction inspection is unavailable",
        )),
    }
}
#[cfg(windows)]
pub(crate) fn create_at(_: &Dir, _: &str, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Junction creation is unavailable",
    ))
}
#[cfg(windows)]
pub(crate) fn remove_at(_: &Dir, _: &str) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Junction removal is unavailable",
    ))
}

#[cfg(test)]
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
