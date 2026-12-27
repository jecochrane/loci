//! Atomic single-file replacement.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Replace a file atomically with exact bytes, preserving its permissions.
///
/// Staging is unique and on the destination filesystem. A failed replacement
/// never removes the old destination. Concurrent read-modify-write operations
/// are not serialized.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_with(path, bytes, replace)
}

fn replace(mut temporary: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    for attempt in 0..20 {
        match temporary.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) => {
                // Windows readers and concurrent replacements can briefly keep a
                // destination delete-pending. Retry replacement, never deletion.
                if cfg!(windows)
                    && matches!(error.error.raw_os_error(), Some(5 | 32 | 33))
                    && attempt < 19
                {
                    temporary = error.file;
                    std::thread::sleep(std::time::Duration::from_millis(5));
                } else {
                    return Err(error.error);
                }
            }
        }
    }
    unreachable!()
}

fn atomic_write_with(
    path: &Path,
    bytes: &[u8],
    replace: impl FnOnce(tempfile::NamedTempFile, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let parent = parent_directory(path);
    fs::create_dir_all(parent)?;
    let permissions = match fs::metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("cannot replace non-file {}", path.display()),
                ));
            }
            if metadata.permissions().readonly() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("cannot replace read-only file {}", path.display()),
                ));
            }
            Some(metadata.permissions())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut temporary = tempfile::Builder::new()
        .prefix(".loci-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.flush()?;
    if let Some(permissions) = permissions {
        #[cfg(windows)]
        copy_windows_permissions(path, temporary.path())?;
        temporary.as_file().set_permissions(permissions)?;
    }
    temporary.as_file().sync_all()?;
    replace(temporary, path)
}

#[cfg(windows)]
fn copy_windows_permissions(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows_sys::Win32::Security::{
        GetFileSecurityW, GetSecurityDescriptorControl, SetFileSecurityW,
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, SE_DACL_PROTECTED,
        UNPROTECTED_DACL_SECURITY_INFORMATION,
    };
    let source: Vec<_> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<_> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let information =
        DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION;
    let mut needed = 0;
    // The first call queries the descriptor size. A u32 buffer supplies the
    // alignment required by SECURITY_DESCRIPTOR as well as enough bytes.
    unsafe {
        GetFileSecurityW(
            source.as_ptr(),
            information,
            std::ptr::null_mut(),
            0,
            &mut needed,
        );
    }
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut descriptor = vec![0u32; (needed as usize).div_ceil(4)];
    let descriptor_pointer = descriptor.as_mut_ptr().cast();
    let mut control = 0;
    let mut revision = 0;
    // All pointers refer to live, aligned buffers; both paths are NUL terminated.
    unsafe {
        if GetFileSecurityW(
            source.as_ptr(),
            information,
            descriptor_pointer,
            needed,
            &mut needed,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if GetSecurityDescriptorControl(descriptor_pointer, &mut control, &mut revision) == 0 {
            return Err(io::Error::last_os_error());
        }
        let protection = if control & SE_DACL_PROTECTED != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        if SetFileSecurityW(
            destination.as_ptr(),
            information | protection,
            descriptor_pointer,
        ) == 0
        {
            let error = io::Error::last_os_error();
            // Setting the owner or group needs WRITE_OWNER, which Modify access
            // (for example, folders created under C:\) does not grant. The
            // replacement is already owned by the current user, so keep the DACL.
            if error.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32)
                || SetFileSecurityW(
                    destination.as_ptr(),
                    DACL_SECURITY_INFORMATION | protection,
                    descriptor_pointer,
                ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    fn fixture() -> tempfile::TempDir {
        fs::create_dir_all("target").unwrap();
        tempfile::Builder::new()
            .prefix("persistence-test-")
            .tempdir_in("target")
            .unwrap()
    }

    #[test]
    fn creates_and_replaces_exact_bytes_without_staging_leaks_or_lock_sidecars() {
        let directory = fixture();
        let path = directory.path().join("nested").join("state.json");
        atomic_write(&path, b"{\"old\": true}\n").unwrap();
        atomic_write(&path, b"{\"new\":true}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{\"new\":true}");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn failed_replacement_preserves_old_bytes_and_cleans_staging() {
        let directory = fixture();
        let path = directory.path().join("state.json");
        let old = b" \n{\"old\": true}\r\n";
        fs::write(&path, old).unwrap();
        let error = atomic_write_with(&path, b"new", |_, _| {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected"))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&path).unwrap(), old);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn readonly_destination_is_preserved() {
        let directory = fixture();
        let path = directory.path().join("state.json");
        fs::write(&path, b"old").unwrap();
        let original = fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly).unwrap();
        let result = atomic_write(&path, b"new");
        let contents = fs::read(&path).unwrap();
        let retained = fs::metadata(&path).unwrap().permissions().readonly();
        fs::set_permissions(&path, original).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(contents, b"old");
        assert!(retained);
    }

    #[cfg(windows)]
    #[test]
    fn replacement_denied_by_open_handle_preserves_exact_old_bytes() {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = fixture();
        let path = directory.path().join("state.json");
        let original = b" \n{\"old\":true}\r\n";
        fs::write(&path, original).unwrap();
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(3) // Allow readers/writers, but deny deletion/replacement.
            .open(&path)
            .unwrap();
        assert!(atomic_write(&path, b"new").is_err());
        drop(handle);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn preserves_windows_access_control_and_inheritance_protection() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Security::{
            GetFileSecurityW, SetFileSecurityW, DACL_SECURITY_INFORMATION,
            GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION,
        };
        fn descriptor(path: &[u16]) -> Vec<u32> {
            let information =
                DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION;
            let mut needed = 0;
            unsafe {
                GetFileSecurityW(
                    path.as_ptr(),
                    information,
                    std::ptr::null_mut(),
                    0,
                    &mut needed,
                );
            }
            assert!(needed > 0);
            let mut buffer = vec![0; (needed as usize).div_ceil(4)];
            unsafe {
                assert_ne!(
                    GetFileSecurityW(
                        path.as_ptr(),
                        information,
                        buffer.as_mut_ptr().cast(),
                        needed,
                        &mut needed,
                    ),
                    0
                );
            }
            buffer
        }
        let directory = fixture();
        let path = directory.path().join("state.json");
        fs::write(&path, b"old").unwrap();
        let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut original = descriptor(&wide);
        unsafe {
            assert_ne!(
                SetFileSecurityW(
                    wide.as_ptr(),
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    original.as_mut_ptr().cast(),
                ),
                0
            );
        }
        let original = descriptor(&wide);
        atomic_write(&path, b"new").unwrap();
        assert_eq!(descriptor(&wide), original);
    }

    #[cfg(windows)]
    #[test]
    fn replaces_files_without_permission_to_change_owner() {
        // Folders created under C:\ grant Modify, which lacks WRITE_OWNER.
        let directory = fixture();
        let restricted = directory.path().join("modify-only");
        fs::create_dir(&restricted).unwrap();
        let status = std::process::Command::new("icacls")
            .arg(&restricted)
            .args(["/inheritance:r", "/grant:r", "*S-1-1-0:(OI)(CI)M"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let path = restricted.join("state.json");
        fs::write(&path, b"old").unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read_dir(&restricted).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn preserves_unix_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let directory = fixture();
        let path = directory.path().join("state.json");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[test]
    fn concurrent_replacements_are_always_complete_json() {
        let directory = fixture();
        let path = directory.path().join("state.json");
        let old = serde_json::to_vec(&vec!["old"; 1024]).unwrap();
        let new = serde_json::to_vec(&vec!["new"; 2048]).unwrap();
        atomic_write(&path, &old).unwrap();
        thread::scope(|scope| {
            for bytes in [&old, &new] {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..30 {
                        atomic_write(path, bytes).unwrap();
                    }
                });
            }
            for _ in 0..200 {
                let observed = fs::read(&path).unwrap();
                assert!(observed == old || observed == new);
            }
        });
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
