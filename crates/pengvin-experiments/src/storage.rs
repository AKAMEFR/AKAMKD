use anyhow::{Context, Result};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub use pengvin_core::paths::{data_home as data, home, state_home as state};
pub use pengvin_link::key;
pub fn root() -> PathBuf {
    data().join("experiments-v1")
}
pub fn cache() -> PathBuf {
    pengvin_core::paths::cache_home().join("experiments-v1")
}
pub fn folder(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder
        .create(path)
        .with_context(|| path.display().to_string())
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn lock(path: &Path) -> Result<Option<fs::File>> {
    let mut opts = fs::OpenOptions::new();
    opts.create(true).truncate(false).write(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result == 0 {
            return Ok(Some(file));
        }
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(error.into())
        }
    }
    #[cfg(not(unix))]
    {
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }
}

pub fn experiment(text: &str) -> Result<crate::model::Experiment> {
    Ok(serde_json::from_str(text)?)
}

pub fn record(bytes: &[u8]) -> Result<crate::model::Record> {
    let raw = zstd::bulk::decompress(bytes, crate::wire::RECORD_LIMIT)?;
    Ok(serde_json::from_slice(&raw)?)
}
