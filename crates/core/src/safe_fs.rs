//! Handle-relative, no-follow readers for imported content.
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use std::{
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidInput)
}

pub(crate) fn checked_directory(dir: Dir) -> io::Result<Dir> {
    let metadata = dir.dir_metadata()?;
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    if !metadata.is_dir() || metadata.is_symlink() {
        return Err(invalid());
    }
    Ok(dir)
}

/// Only the filesystem anchor uses ambient authority; every named component is no-follow.
pub(crate) fn open_root(path: &Path) -> io::Result<Dir> {
    if !path.is_absolute() {
        return Err(invalid());
    }
    let mut anchor = PathBuf::new();
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir if names.is_empty() => {
                anchor.push(component.as_os_str())
            }
            Component::Normal(name) => names.push(name),
            _ => return Err(invalid()),
        }
    }
    let mut dir = checked_directory(Dir::open_ambient_dir(anchor, ambient_authority())?)?;
    for name in names {
        dir = checked_directory(dir.open_dir_nofollow(name)?)?;
    }
    Ok(dir)
}

pub(crate) fn open_dir(root: &Dir, path: &Path) -> io::Result<Dir> {
    let mut dir = root.try_clone()?;
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Err(invalid());
        };
        dir = checked_directory(dir.open_dir_nofollow(name)?)?;
    }
    Ok(dir)
}

pub(crate) fn read(root: &Dir, path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    read_zeroized(root, path, limit).map(|mut bytes| std::mem::take(&mut *bytes))
}

/// Bounded no-follow read for data that may contain secret bytes, including on error.
pub(crate) fn read_zeroized(
    root: &Dir,
    path: &Path,
    limit: usize,
) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    for component in path.components() {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        if !name.to_str().is_some_and(permitted_component) {
            return Err(invalid());
        }
    }
    read_checked(root, path, limit)
}

/// Fixed MCP-config exception. Does not weaken the general hidden-file guard.
pub(crate) fn read_mcp_config(home: &Dir) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    read_checked(home, Path::new(".claude.json"), 1024 * 1024)
}

/// Fixed Codex config reader; content remains zeroized on failed reads.
pub(crate) fn read_codex_config(root: &Dir) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    read_checked(root, Path::new("config.toml"), 1024 * 1024)
}

/// Fixed Antigravity config reader; secret bytes stay in a zeroized allocation.
pub(crate) fn read_antigravity_config(root: &Dir) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    read_checked(root, Path::new("mcp_config.json"), 1024 * 1024)
}

fn read_checked(root: &Dir, path: &Path, limit: usize) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    let parent = open_dir(root, path.parent().ok_or_else(invalid)?)?;
    let name = path.file_name().ok_or_else(invalid)?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = parent.open_with(name, &options)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    if !metadata.is_file()
        || metadata.is_symlink()
        || cap_fs_ext::MetadataExt::nlink(&metadata) != 1
    {
        return Err(invalid());
    }
    if metadata.len() > limit as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    // Never grow a secret-bearing allocation. Reject growth after handle metadata.
    let admitted = usize::try_from(metadata.len()).map_err(|_| invalid())?;
    let mut bytes = zeroize::Zeroizing::new(vec![0u8; admitted + 1]);
    let mut used = 0;
    let mut reader = file.take(admitted as u64 + 1);
    while used < bytes.len() {
        let count = reader.read(&mut bytes[used..])?;
        if count == 0 {
            break;
        }
        used += count;
    }
    if used > admitted || used > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    bytes.truncate(used);
    Ok(bytes)
}

/// Shared pre-open guard. These names cannot reach file-content reads.
pub(crate) fn permitted_component(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default();
    !name.starts_with('.')
        && !name.contains(':')
        && !name.ends_with(['.', ' '])
        && !matches!(
            stem,
            "credential"
                | "credentials"
                | "auth"
                | "token"
                | "tokens"
                | "secret"
                | "secrets"
                | "api_key"
                | "apikey"
                | "access_token"
                | "refresh_token"
                | "application_default_credentials"
                | "id_rsa"
                | "id_ed25519"
                | "id_ecdsa"
                | "id_dsa"
                | "con"
                | "prn"
                | "aux"
                | "nul"
        )
        && !(stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        && ![".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "seiri-reader-{}",
                crate::profile_store::unique_id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            assert_eq!(
                self.0.parent(),
                Some(std::env::temp_dir().canonicalize().unwrap().as_path())
            );
            assert!(self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("seiri-reader-"));
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn credential_guard_runs_before_parent_resolution_or_content_open() {
        let fixture = Fixture::new();
        let root = open_root(&fixture.0).unwrap();
        for name in [
            ".credentials.json",
            ".env",
            ".env.local",
            "id_ecdsa",
            "id_dsa",
            "application_default_credentials.json",
            "credentials.yaml",
        ] {
            // The parent does not exist. InvalidInput proves rejection before resolving it.
            assert_eq!(
                read(&root, &Path::new("absent-parent").join(name), 1024)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn a_candidate_replaced_after_listing_is_rechecked_on_the_open_handle() {
        let fixture = Fixture::new();
        fs::write(fixture.0.join("item.md"), "allowed source").unwrap();
        fs::write(fixture.0.join("sentinel"), "synthetic protected bytes").unwrap();
        let root = open_root(&fixture.0).unwrap();
        assert!(root
            .entries()
            .unwrap()
            .any(|entry| entry.unwrap().file_name() == "item.md"));
        fs::remove_file(fixture.0.join("item.md")).unwrap();
        fs::hard_link(fixture.0.join("sentinel"), fixture.0.join("item.md")).unwrap();
        assert_eq!(
            read(&root, Path::new("item.md"), 1024).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
