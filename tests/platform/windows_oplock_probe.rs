//! Synthetic Windows-only experiment, not production or a safety proof.
//! Build on Windows: rustc --edition 2021 tests/platform/windows_oplock_probe.rs
//! Run: windows_oplock_probe.exe (use a disposable local volume via TEMP).
//! Each scenario is killed after 8 seconds; no recursive cleanup is attempted.
//! Results are filesystem/OS specific. This does not exercise root swaps, ACLs,
//! hard links, recovery, attacker races, remote shares, or persistent crashes.
//! Shared/dual oplock keys are NOT tested; no undocumented native ABI is assumed.
#![cfg(windows)]
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DELETE: u32 = 0x10000;
const SHARE_ALL: u32 = 7;
const OVERLAPPED_FLAG: u32 = 0x40000000;
const FSCTL_REQUEST_OPLOCK: u32 = 0x90000 | (144 << 2);
const IO_PENDING: i32 = 997;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;
#[repr(C)]
struct Overlapped {
    internal: usize,
    high: usize,
    offset: u32,
    offset_high: u32,
    event: RawHandle,
}
#[repr(C)]
struct Input {
    version: u16,
    length: u16,
    level: u32,
    flags: u32,
}
#[repr(C)]
#[derive(Default)]
struct Output {
    version: u16,
    length: u16,
    original: u32,
    new: u32,
    flags: u32,
    access: u32,
    share: u16,
}
#[repr(C)]
struct Rename {
    replace: u8,
    root: RawHandle,
    length: u32,
    name: [u16; 1024],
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
#[link(name = "kernel32")]
extern "system" {
    fn CreateEventW(attrs: *const c_void, manual: i32, initial: i32, name: *const u16)
        -> RawHandle;
    fn CloseHandle(h: RawHandle) -> i32;
    fn DeviceIoControl(
        h: RawHandle,
        code: u32,
        input: *const c_void,
        in_len: u32,
        output: *mut c_void,
        out_len: u32,
        returned: *mut u32,
        ov: *mut Overlapped,
    ) -> i32;
    fn WaitForSingleObject(h: RawHandle, ms: u32) -> u32;
    fn GetOverlappedResult(h: RawHandle, ov: *mut Overlapped, bytes: *mut u32, wait: i32) -> i32;
    fn GetFileInformationByHandle(h: RawHandle, info: *mut FileInfo) -> i32;
    fn SetFileInformationByHandle(h: RawHandle, class: u32, info: *const c_void, size: u32) -> i32;
    fn CreateFileMappingW(
        h: RawHandle,
        attrs: *const c_void,
        protect: u32,
        high: u32,
        low: u32,
        name: *const u16,
    ) -> RawHandle;
    fn MapViewOfFile(h: RawHandle, access: u32, high: u32, low: u32, size: usize) -> *mut c_void;
    fn UnmapViewOfFile(p: *const c_void) -> i32;
    fn FlushViewOfFile(p: *const c_void, size: usize) -> i32;
}
fn error() -> String {
    format!("{:?}", std::io::Error::last_os_error().raw_os_error())
}
fn open(path: &Path, async_flag: bool) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .access_mode(0xc0000000 | DELETE)
        .share_mode(SHARE_ALL)
        .custom_flags(if async_flag { OVERLAPPED_FLAG } else { 0 })
        .open(path)
}
fn create(path: &Path, bytes: &[u8]) {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .unwrap();
    f.write_all(bytes).unwrap();
}
fn describe(path: &Path) {
    match File::open(path) {
        Ok(f) => {
            let mut info = FileInfo::default();
            let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) };
            if ok == 0 {
                println!("{} identity error={}", path.display(), error());
                return;
            }
            println!(
                "{} id=({}, {}, {}) bytes={:?}",
                path.display(),
                info.volume,
                info.index_high,
                info.index_low,
                fs::read(path)
            );
        }
        Err(e) => println!("{} open error={:?}", path.display(), e.raw_os_error()),
    }
}
fn completion(file: &File, ov: &mut Overlapped, output: &Output) {
    let mut bytes = 0;
    let ok = unsafe { GetOverlappedResult(file.as_raw_handle(), ov, &mut bytes, 0) };
    let err = if ok == 0 { error() } else { "none".to_owned() };
    println!(
        "completed I/O ok={ok} error={err} bytes={bytes} status={} original={} new={} flags={}",
        ov.internal, output.original, output.new, output.flags
    );
}
// Allocate request state for the process lifetime: the asynchronous request may
// still reference it until process exit, including on a timeout or cancellation.
fn grant(
    file: &File,
    level: u32,
) -> Result<(&'static mut Overlapped, &'static mut Output), String> {
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(format!("CreateEventW error={}", error()));
    }
    let ov = Box::leak(Box::new(Overlapped {
        internal: 0,
        high: 0,
        offset: 0,
        offset_high: 0,
        event,
    }));
    let input = Box::leak(Box::new(Input {
        version: 1,
        length: std::mem::size_of::<Input>() as u16,
        level,
        flags: 1,
    }));
    let out = Box::leak(Box::new(Output {
        version: 1,
        length: std::mem::size_of::<Output>() as u16,
        ..Output::default()
    }));
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_REQUEST_OPLOCK,
            (input as *const Input).cast(),
            std::mem::size_of::<Input>() as u32,
            (out as *mut Output).cast(),
            std::mem::size_of::<Output>() as u32,
            std::ptr::null_mut(),
            ov,
        )
    };
    let err = std::io::Error::last_os_error().raw_os_error();
    if ok == 0 && err == Some(IO_PENDING) {
        Ok((ov, out))
    } else {
        Err(format!(
            "UNSUPPORTED/not granted DeviceIoControl ok={ok} error={err:?} output_flags={}",
            out.flags
        ))
    }
}
fn rename(file: &File, destination: &Path, replace: bool) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    let name: Vec<u16> = destination.as_os_str().encode_wide().collect();
    if name.len() > 1024 {
        return Err("destination too long".into());
    }
    let mut info = Rename {
        replace: u8::from(replace),
        root: std::ptr::null_mut(),
        length: (name.len() * 2) as u32,
        name: [0; 1024],
    };
    info.name[..name.len()].copy_from_slice(&name);
    let len = std::mem::offset_of!(Rename, name) + name.len() * 2;
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            3,
            (&info as *const Rename).cast(),
            len as u32,
        )
    } == 0
    {
        Err(format!("rename error={}", error()))
    } else {
        Ok(())
    }
}
fn disposition(file: &File) -> Result<(), String> {
    let delete: u8 = 1;
    if unsafe {
        SetFileInformationByHandle(file.as_raw_handle(), 4, (&delete as *const u8).cast(), 1)
    } == 0
    {
        Err(format!("disposition error={}", error()))
    } else {
        Ok(())
    }
}
fn scenario(level: u32, action: &str) {
    let dir = std::env::temp_dir().join(format!(
        "seiri-oplock-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let target = dir.join("target");
    let source = dir.join("source");
    create(&target, b"target-original");
    create(&source, b"source-proposed");
    describe(&target);
    describe(&source);
    // Preserve a writable mapping created before the oplock request, but close its
    // file handle so failure is not merely attributable to an extra open handle.
    let mut mapping = None;
    if action == "mapping" {
        let file = open(&target, false).unwrap();
        let section = unsafe {
            CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                4,
                0,
                0,
                std::ptr::null(),
            )
        };
        assert!(!section.is_null(), "CreateFileMappingW error={}", error());
        let view = unsafe { MapViewOfFile(section, 2, 0, 0, 0) };
        assert!(!view.is_null(), "MapViewOfFile error={}", error());
        drop(file);
        mapping = Some((section, view));
    }
    let holder = open(&target, true).unwrap();
    let (ov, output) = match grant(&holder, level) {
        Ok(x) => x,
        Err(e) => {
            println!("{e}");
            return;
        }
    };
    println!("GRANTED level={level} action={action}");
    if let Some((section, view)) = mapping {
        unsafe {
            *(view as *mut u8) = b'X';
        }
        assert_ne!(
            unsafe { FlushViewOfFile(view, 0) },
            0,
            "FlushViewOfFile error={}",
            error()
        );
        let wait = unsafe { WaitForSingleObject(ov.event, 200) };
        println!("mapping write performed; event_wait={wait}");
        if wait == WAIT_OBJECT_0 {
            completion(&holder, ov, output);
        }
        assert_ne!(
            unsafe { UnmapViewOfFile(view) },
            0,
            "UnmapViewOfFile error={}",
            error()
        );
        assert_ne!(
            unsafe { CloseHandle(section) },
            0,
            "CloseHandle error={}",
            error()
        );
        drop(holder);
        let bytes = fs::read(&target).unwrap();
        assert_eq!(bytes, b"Xarget-original");
        println!("verified flushed mapped bytes={bytes:?}");
        describe(&target);
        return;
    }
    if action == "own_rename" || action == "own_disposition" {
        // A same-handle call may block; the parent enforces the deadline.
        let result = if action == "own_rename" {
            rename(&holder, &dir.join("owned-moved"), false)
        } else {
            disposition(&holder)
        };
        println!("same-handle operation result={result:?}");
        let wait = unsafe { WaitForSingleObject(ov.event, 200) };
        println!("same-handle break_wait={wait} (0=signaled, 258=timeout)");
        if wait == WAIT_OBJECT_0 {
            completion(&holder, ov, output);
        }
        drop(holder);
        describe(&target);
        describe(&dir.join("owned-moved"));
        return;
    }
    // Independent operation runs on a thread: an oplock break can block it until
    // holder close. A parent process imposes the hard deadline on every scenario.
    let (tx, rx) = mpsc::channel();
    let act = action.to_owned();
    let target2 = target.clone();
    let source2 = source.clone();
    thread::spawn(move || {
        let result = match act.as_str() {
            "open" => open(&target2, false)
                .map(|_| ())
                .map_err(|e| format!("open error={:?}", e.raw_os_error())),
            "replace" => open(&source2, false)
                .map_err(|e| format!("open source error={:?}", e.raw_os_error()))
                .and_then(|f| rename(&f, &target2, true)),
            // This separately opened handle may itself trigger the break.
            "disposition" => open(&target2, false)
                .map_err(|e| format!("open target error={:?}", e.raw_os_error()))
                .and_then(|f| disposition(&f)),
            "rename" => open(&target2, false)
                .map_err(|e| format!("open target error={:?}", e.raw_os_error()))
                .and_then(|f| rename(&f, &source2.with_file_name("moved"), false)),
            _ => unreachable!(),
        };
        let _ = tx.send(result);
    });
    let wait = unsafe { WaitForSingleObject(ov.event, 1000) };
    println!("break_wait={wait} (0=signaled, 258=timeout)");
    if wait == WAIT_OBJECT_0 {
        completion(&holder, ov, output);
    } else if wait != WAIT_TIMEOUT {
        println!("wait error={}", error());
    }
    match rx.recv_timeout(Duration::from_millis(300)) {
        Ok(result) => println!("operation while holder open: {result:?}"),
        Err(_) => println!("operation still pending while holder open"),
    }
    drop(holder); // implicit acknowledgement; no claim that protection remains.
    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(result) => println!("operation after holder close: {result:?}"),
        Err(_) => println!("operation did not report after close (or already reported)"),
    }
    describe(&target);
    describe(&source);
    describe(&dir.join("moved"));
    // Leak event/request memory intentionally; process exits immediately afterward.
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 4 && args[1] == "--child" {
        scenario(args[2].parse().unwrap(), &args[3]);
        return;
    }
    let exe: PathBuf = std::env::current_exe().unwrap();
    println!("UNSUPPORTED BY PROBE: shared/dual oplock keys are not tested");
    // CACHE_READ=1, CACHE_HANDLE=2, CACHE_WRITE=4: RW=5, RWH=7.
    for level in [5, 7] {
        for action in [
            "mapping",
            "open",
            "replace",
            "rename",
            "disposition",
            "own_rename",
            "own_disposition",
        ] {
            println!("=== level={level} action={action} ===");
            let mut child = std::process::Command::new(&exe)
                .args(["--child", &level.to_string(), action])
                .spawn()
                .unwrap();
            let start = Instant::now();
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    println!("child exit={status}");
                    break;
                }
                if start.elapsed() > Duration::from_secs(8) {
                    println!("TIMEOUT: terminating child; outcome inconclusive");
                    child.kill().unwrap();
                    let _ = child.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}
