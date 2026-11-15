//! Skill links accessed relative to an already verified directory handle.
use cap_std::fs::Dir;
use std::{io, path::PathBuf};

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

// cap-std opens the final reparse point without following it, relative to the
// verified parent. Unknown or non-link entries stay fail-closed.
#[cfg(windows)]
pub(crate) fn inspect_at(parent: &Dir, name: &str) -> io::Result<LinkState> {
    match parent.symlink_metadata(name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(LinkState::Missing),
        Err(error) => Err(error),
        Ok(_) => parent.read_link_contents(name).map(LinkState::Link),
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn reads_junction_target_from_open_parent_without_following_it() {
        let root = tempfile::tempdir().unwrap();
        let skills = root.path().join("skills");
        let target = root.path().join("target");
        std::fs::create_dir(&skills).unwrap();
        std::fs::create_dir(&target).unwrap();
        junction::create(&target, skills.join("demo")).unwrap();
        let parent = crate::safe_fs::open_root(&skills).unwrap();

        match inspect_at(&parent, "demo").unwrap() {
            LinkState::Link(actual) => assert_eq!(actual, target),
            _ => panic!("expected junction"),
        }
        assert!(matches!(
            inspect_at(&parent, "missing"),
            Ok(LinkState::Missing)
        ));
        assert!(junction::exists(skills.join("demo")).unwrap());
    }
}
