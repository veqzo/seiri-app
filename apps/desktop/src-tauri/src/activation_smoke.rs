//! Compiled only into explicitly requested smoke artifacts, never default builds.
use std::path::{Path, PathBuf};

pub fn home() -> Result<PathBuf, String> {
    let path = std::env::var_os("SEIRI_ACTIVATION_SMOKE_HOME")
        .map(PathBuf::from)
        .ok_or("Set the activation smoke fixture root.")?;
    validate(&path)
}
fn validate(path: &Path) -> Result<PathBuf, String> {
    let fail = || {
        "Activation smoke requires an existing, unlinked seiri-activation-smoke-* directory directly inside the system temp folder, with real .seiri and .claude roots.".to_string()
    };
    if !path.is_absolute() {
        return Err(fail());
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|_| fail())?;
    if !metadata.is_dir() || metadata.is_symlink() {
        return Err(fail());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(fail());
        }
    }
    let path = path.canonicalize().map_err(|_| fail())?;
    let temporary = std::env::temp_dir().canonicalize().map_err(|_| fail())?;
    if path.parent() != Some(temporary.as_path())
        || !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("seiri-activation-smoke-"))
    {
        return Err(fail());
    }
    seiri_core::file_transactions::FileTransactions::open(
        &path.join(".seiri"),
        &path.join(".claude"),
    )
    .map_err(|_| fail())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> PathBuf {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-activation-smoke-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join(".seiri")).unwrap();
        std::fs::create_dir(root.join(".claude")).unwrap();
        root
    }
    #[test]
    fn only_real_fixture_roots_are_accepted() {
        let root = fixture();
        assert_eq!(validate(&root).unwrap(), root);
        assert!(validate(Path::new("relative")).is_err());
        assert!(validate(root.parent().unwrap()).is_err());
        std::fs::remove_dir(root.join(".claude")).unwrap();
        assert!(validate(&root).is_err());
        std::fs::remove_dir(root.join(".seiri")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
