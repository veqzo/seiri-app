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

// cap-std opens the final reparse point without following it, relative to the
// verified parent. Unknown or non-link entries stay fail-closed.
#[cfg(windows)]
pub(crate) fn inspect_at(parent: &Dir, name: &str) -> io::Result<LinkState> {
    match parent.symlink_metadata(name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(LinkState::Missing),
        Err(error) => Err(error),
        Ok(metadata) => match parent.read_link_contents(name) {
            Ok(target) => Ok(LinkState::Link(target)),
            // A real file or folder is not a reparse point and has no link target.
            Err(_) if !metadata.file_type().is_symlink() => Ok(LinkState::Other),
            Err(error) => Err(error),
        },
    }
}

/// Removes the link `name` only while it still points at `expected`. The entry is
/// removed itself; neither the target nor a real folder is ever touched.
/// A swap between the check and the removal by a local process is a known limit
/// (ADR 0024), the same as for the path-based inspection.
pub(crate) fn remove_at(parent: &Dir, name: &str, expected: &Path) -> io::Result<()> {
    match inspect_at(parent, name)? {
        LinkState::Link(actual) if actual == expected => remove_entry(parent, name),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "entry is not the expected link",
        )),
    }
}

#[cfg(not(windows))]
fn remove_entry(parent: &Dir, name: &str) -> io::Result<()> {
    parent.remove_file(name)
}

// A junction is a directory reparse point; `remove_dir` removes the point only.
#[cfg(windows)]
fn remove_entry(parent: &Dir, name: &str) -> io::Result<()> {
    parent.remove_dir(name)
}

/// Creates the link `name` exclusively; an existing entry is never replaced.
/// `parent_path` is the absolute path of `parent`; only Windows needs it.
#[cfg(not(windows))]
pub(crate) fn create_at(
    parent: &Dir,
    _parent_path: &Path,
    name: &str,
    target: &Path,
) -> io::Result<()> {
    parent.symlink_contents(target, name)
}

// The junction API has no handle-relative variant. The path must still name the
// verified folder; a swap right after that check is a known limit (ADR 0024).
// `junction::create` fails when the entry exists, so nothing is replaced.
#[cfg(windows)]
pub(crate) fn create_at(
    parent: &Dir,
    parent_path: &Path,
    name: &str,
    target: &Path,
) -> io::Result<()> {
    let verified = crate::safe_fs::open_root(parent_path)?;
    let identity = |dir: &Dir| crate::file_transactions::folder_identity(dir);
    if identity(&verified)? != identity(parent)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skills folder changed",
        ));
    }
    junction::create(target, parent_path.join(name))
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |time| time.as_nanos());
            let path =
                std::env::temp_dir().join(format!("seiri-link-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(path.join("skills")).unwrap();
            std::fs::create_dir(path.join("target")).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_junction_target_from_open_parent_without_following_it() {
        let root = Temp::new();
        let skills = root.0.join("skills");
        let target = root.0.join("target");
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

    #[test]
    fn creates_and_removes_a_junction_without_touching_the_target() {
        let root = Temp::new();
        let skills = root.0.join("skills");
        let target = root.0.join("target");
        std::fs::write(target.join("SKILL.md"), b"x").unwrap();
        let parent = crate::safe_fs::open_root(&skills).unwrap();

        create_at(&parent, &skills, "demo", &target).unwrap();
        assert!(junction::exists(skills.join("demo")).unwrap());
        // An existing entry is never replaced.
        assert!(create_at(&parent, &skills, "demo", &target).is_err());
        // A wrong expected target is refused.
        assert!(remove_at(&parent, "demo", &root.0.join("other")).is_err());
        remove_at(&parent, "demo", &target).unwrap();
        assert!(!skills.join("demo").exists());
        assert!(target.join("SKILL.md").exists());
    }

    #[test]
    fn create_refuses_a_path_that_names_another_folder() {
        let root = Temp::new();
        let skills = root.0.join("skills");
        let target = root.0.join("target");
        let parent = crate::safe_fs::open_root(&skills).unwrap();
        assert!(create_at(&parent, &target, "demo", &target).is_err());
        assert!(!skills.join("demo").exists());
    }
}
