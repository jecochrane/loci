//! Cross-process serialization for LOCI-owned mutations.

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct ResourceLock {
    _file: File,
}

pub fn acquire(resource: &Path) -> io::Result<ResourceLock> {
    acquire_with_timeout(resource, LOCK_TIMEOUT)
}

fn acquire_with_timeout(resource: &Path, timeout: Duration) -> io::Result<ResourceLock> {
    let identity = crate::paths::identity(resource)?;
    let mut key = identity.to_string_lossy().into_owned();
    if cfg!(windows) {
        key.make_ascii_lowercase();
    }
    let digest = Sha256::digest(key.as_bytes());
    let directory = lock_directory();
    fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{digest:x}.lock"));
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)?;
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(ResourceLock { _file: file }),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "timed out waiting for LOCI to finish using {}",
                        resource.display()
                    ),
                ));
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
}

fn lock_directory() -> PathBuf {
    directories::BaseDirs::new()
        .map(|directories| directories.cache_dir().join("LOCI/locks"))
        .unwrap_or_else(|| std::env::temp_dir().join("LOCI/locks"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn lock_times_out_while_another_operation_holds_the_resource() {
        let temp = TempDir::new().unwrap();
        let resource = temp.path().join("workspace");
        fs::create_dir(&resource).unwrap();
        let _held = acquire(&resource).unwrap();
        let error = acquire_with_timeout(&resource, Duration::from_millis(60)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("workspace"));
    }

    #[test]
    fn operating_system_releases_lock_after_owner_exits() {
        let temp = TempDir::new().unwrap();
        let resource = temp.path().join("workspace");
        fs::create_dir(&resource).unwrap();
        let lock = acquire(&resource).unwrap();
        drop(lock);
        assert!(acquire(&resource).is_ok());
    }
}
