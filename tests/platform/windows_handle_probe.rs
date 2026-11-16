//! Standalone Windows experiment: `rustc --test tests/platform/windows_handle_probe.rs
//! -o windows_handle_probe.exe` and run `windows_handle_probe.exe --nocapture`
//! on a disposable local volume so unsupported results are visible.
//! This is not production code or proof of safe replacement of an existing target.
//! The relative Win32 rename has returned ERROR_INVALID_PARAMETER (87) on a native
//! owner probe. If that happens here, rename tests report unsupported and return;
//! a passing test process must not be interpreted as evidence of rename support.
//! It does not test root path traversal, reparse points, hard links, ACLs, crashes,
//! other filesystems, or network shares. Existing-target replacement remains unresolved.
//! It deliberately leaves its synthetic directories in the system temporary directory;
//! no path-based teardown is attempted after a directory could have been substituted.
#![cfg(windows)]

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const DELETE: u32 = 0x0001_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_RENAME_INFO: u32 = 3;
const FILE_DISPOSITION_INFO: u32 = 4;
const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_INVALID_PARAMETER: i32 = 87;
const ERROR_FILE_EXISTS: i32 = 80;
const ERROR_ALREADY_EXISTS: i32 = 183;

#[link(name = "kernel32")]
extern "system" {
    fn SetFileInformationByHandle(
        handle: *mut std::ffi::c_void,
        class: u32,
        info: *const std::ffi::c_void,
        size: u32,
    ) -> i32;
    fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, info: *mut FileInfo) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct FileInfo {
    attributes: u32,
    creation: [u32; 2],
    access: [u32; 2],
    write: [u32; 2],
    volume: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}

fn identity(file: &File) -> (u32, u32, u32) {
    let mut info = FileInfo::default();
    // SAFETY: info is a writable C-layout buffer and the handle remains open.
    assert_ne!(
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) },
        0
    );
    (info.volume, info.index_high, info.index_low)
}

#[repr(C)]
struct RenameInfo {
    replace: u8,
    root: *mut std::ffi::c_void,
    length: u32,
    name: [u16; 64],
}

fn rename_to_absent(file: &File, root: &File, name: &str) -> std::io::Result<()> {
    let encoded: Vec<u16> = name.encode_utf16().collect();
    assert!(encoded.len() <= 64 && !encoded.is_empty());
    let mut info = RenameInfo {
        replace: 0,
        root: root.as_raw_handle(),
        length: (encoded.len() * 2) as u32,
        name: [0; 64],
    };
    info.name[..encoded.len()].copy_from_slice(&encoded);
    let size = std::mem::offset_of!(RenameInfo, name) + encoded.len() * 2;
    // SAFETY: the C-layout buffer and both file handles stay valid for the call.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FILE_RENAME_INFO,
            (&info as *const RenameInfo).cast(),
            size as u32,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn delete_by_handle(file: &File) -> std::io::Result<()> {
    let disposition: u8 = 1;
    // SAFETY: the one-byte FILE_DISPOSITION_INFO and handle stay valid for the call.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FILE_DISPOSITION_INFO,
            (&disposition as *const u8).cast(),
            1,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("seiri-win-probe-{}-{n}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn root(&self) -> File {
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&self.0)
            .unwrap()
    }
    fn source(&self) -> File {
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .access_mode(0xc000_0000 | DELETE)
            .share_mode(0)
            .open(self.0.join("reserved.tmp"))
            .unwrap();
        f.write_all(b"synthetic source").unwrap();
        f.flush().unwrap();
        f
    }
}
#[test]
fn handle_rename_publishes_the_open_file_only_when_destination_absent() {
    let f = Fixture::new();
    let root = f.root();
    let mut source = f.source();
    let source_id = identity(&source);
    assert_eq!(
        fs::rename(f.0.join("reserved.tmp"), f.0.join("swapped.tmp"))
            .unwrap_err()
            .raw_os_error(),
        Some(ERROR_SHARING_VIOLATION)
    );
    assert_eq!(
        OpenOptions::new()
            .write(true)
            .open(f.0.join("reserved.tmp"))
            .unwrap_err()
            .raw_os_error(),
        Some(ERROR_SHARING_VIOLATION)
    );
    if let Err(error) = rename_to_absent(&source, &root, "published") {
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
            eprintln!("UNSUPPORTED: relative Win32 rename returned {error} (87)");
            return;
        }
        panic!("relative Win32 rename failed: {error}");
    }
    assert!(!f.0.join("reserved.tmp").exists());
    use std::io::{Seek, SeekFrom};
    source.seek(SeekFrom::Start(0)).unwrap();
    let mut content = Vec::new();
    source.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"synthetic source");
    drop(source);
    assert_eq!(
        fs::read(f.0.join("published")).unwrap(),
        b"synthetic source"
    );
    assert_eq!(
        identity(&File::open(f.0.join("published")).unwrap()),
        source_id
    );
}

#[test]
fn rename_does_not_replace_existing_destination() {
    let f = Fixture::new();
    let root = f.root();
    let source = f.source();
    fs::write(f.0.join("published"), b"other").unwrap();
    let error = rename_to_absent(&source, &root, "published").unwrap_err();
    if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
        eprintln!("UNSUPPORTED: relative Win32 rename returned {error} (87)");
        return;
    }
    assert!(
        matches!(
            error.raw_os_error(),
            Some(ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS)
        ),
        "unexpected error: {error}"
    );
    assert_eq!(fs::read(f.0.join("published")).unwrap(), b"other");
    drop(source);
    assert_eq!(
        fs::read(f.0.join("reserved.tmp")).unwrap(),
        b"synthetic source"
    );
}

#[test]
fn cleanup_marks_only_the_held_file_for_deletion() {
    let f = Fixture::new();
    let source = f.source();
    fs::write(f.0.join("other"), b"other").unwrap();
    assert_eq!(
        fs::rename(f.0.join("reserved.tmp"), f.0.join("swapped.tmp"))
            .unwrap_err()
            .raw_os_error(),
        Some(ERROR_SHARING_VIOLATION)
    );
    delete_by_handle(&source).unwrap();
    drop(source);
    assert!(!f.0.join("reserved.tmp").exists());
    assert_eq!(fs::read(f.0.join("other")).unwrap(), b"other");
}
