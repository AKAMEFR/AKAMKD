use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::failure::{At, Failure};

pub struct Lock {
    _file: File,
}

#[derive(Serialize, Deserialize)]
pub struct Holder {
    pub pid: u32,
    pub command: String,
    pub profile: Option<String>,
    pub started: String,
}

impl fmt::Display for Holder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.command)?;
        if let Some(profile) = &self.profile {
            write!(f, ", profile {profile}")?;
        }
        write!(f, ", pid {}, since {}", self.pid, self.started)
    }
}

pub fn acquire(path: &Path, holder: &Holder, one: &str) -> Result<Lock, Failure> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).at(parent.display())?;
    }
    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .at(path.display())?;
    if !try_lock_exclusive(&file) {
        let mut text = String::new();
        let _ = file.read_to_string(&mut text);
        let held = serde_json::from_str::<Holder>(&text).map_or_else(|_| format!("another {one}"), |holder| holder.to_string());
        return Err(Failure::Locked(format!("one {one} at a time: held by {held}")));
    }
    let text = serde_json::to_string(holder).unwrap_or_default();
    file.set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| writeln!(file, "{text}"))
        .at(path.display())?;
    Ok(Lock { _file: file })
}

#[cfg(unix)]
fn try_lock_exclusive(file: &File) -> bool {
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

#[cfg(target_os = "windows")]
fn try_lock_exclusive(file: &File) -> bool {
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: *mut std::ffi::c_void,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LockFileEx(
            hFile: *mut std::ffi::c_void,
            dwFlags: u32,
            dwReserved: u32,
            nNumberOfBytesToLockLow: u32,
            nNumberOfBytesToLockHigh: u32,
            lpOverlapped: *mut Overlapped,
        ) -> i32;
    }
    const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
    const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
    let mut ov = Overlapped {
        internal: 0,
        internal_high: 0,
        offset: 0,
        offset_high: 0,
        event: std::ptr::null_mut(),
    };
    unsafe {
        LockFileEx(
            file.as_raw_handle().cast(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut ov,
        ) != 0
    }
}

#[cfg(not(any(unix, target_os = "windows")))]
fn try_lock_exclusive(_file: &File) -> bool {
    true
}
