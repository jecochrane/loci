//! Small shared helpers used by the port.

use crate::model::HelperMode;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn stable_digest(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    STANDARD.encode(digest)
}

pub fn file_fingerprint(path: &Path) -> io::Result<String> {
    Ok(bytes_fingerprint(&fs::read(path)?))
}

pub fn bytes_fingerprint(bytes: &[u8]) -> String {
    STANDARD.encode(Sha256::digest(bytes))
}

pub fn tree_fingerprint(path: &Path) -> io::Result<String> {
    tree_fingerprint_with_progress(path, &crate::progress::Progress::default())
}

pub(crate) fn tree_fingerprint_with_progress(
    path: &Path,
    progress: &crate::progress::Progress,
) -> io::Result<String> {
    fn visit(path: &Path, digest: &mut Sha256, phase: &crate::progress::Phase) -> io::Result<()> {
        let metadata = path.symlink_metadata()?;
        if is_link(&metadata) {
            return Err(io::Error::other(
                "cannot fingerprint a redirected helper copy",
            ));
        }
        if metadata.is_dir() {
            digest.update(b"directory\0");
            let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let name = entry.file_name().to_string_lossy().into_owned();
                digest.update((name.len() as u64).to_le_bytes());
                digest.update(name.as_bytes());
                visit(&entry.path(), digest, phase)?;
            }
        } else {
            digest.update(b"file\0");
            let bytes = fs::read(path)?;
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
        phase.advance();
        Ok(())
    }
    let phase = progress.entries(format!("Hashing helper {}", path.display()));
    let mut digest = Sha256::new();
    visit(path, &mut digest, &phase)?;
    Ok(STANDARD.encode(digest.finalize()))
}

pub fn add_helper(root: &Path, source: &Path, mode: HelperMode) -> io::Result<PathBuf> {
    add_helper_with_progress(root, source, mode, &crate::progress::Progress::default())
}

pub(crate) fn add_helper_with_progress(
    root: &Path,
    source: &Path,
    mode: HelperMode,
    progress: &crate::progress::Progress,
) -> io::Result<PathBuf> {
    let phase = progress.entries(format!(
        "{} helper {}",
        if mode == HelperMode::Copy {
            "Copying"
        } else {
            "Linking"
        },
        source.display()
    ));
    let source = fs::canonicalize(source)?;
    if !source.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "helper source is not a directory",
        ));
    }
    fs::create_dir_all(root)?;
    let destination = root.join(source.file_name().unwrap());
    if destination.exists() {
        if mode == HelperMode::Junction
            && fs::canonicalize(&destination).ok().as_ref() == Some(&source)
        {
            return Ok(destination);
        }
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "helper destination already exists: {}",
                destination.display()
            ),
        ));
    }
    match mode {
        HelperMode::Copy => copy_dir(&source, &destination, &phase)?,
        HelperMode::Junction => {
            #[cfg(windows)]
            create_directory_junction(&source, &destination)?;
            #[cfg(not(windows))]
            std::os::unix::fs::symlink(&source, &destination)?;
        }
    }
    Ok(destination)
}

pub fn remove_helper(path: &Path) -> io::Result<bool> {
    remove_path(path)
}

pub fn remove_path(path: &Path) -> io::Result<bool> {
    remove_path_with_progress(path, &crate::progress::Progress::default())
}

pub(crate) fn remove_path_with_progress(
    path: &Path,
    progress: &crate::progress::Progress,
) -> io::Result<bool> {
    let phase = progress.entries(format!("Deleting files in {}", path.display()));
    remove_path_counted(path, &phase)
}

pub(crate) fn remove_path_counted(path: &Path, phase: &crate::progress::Phase) -> io::Result<bool> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if is_link(&metadata) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
            if metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0 {
                fs::remove_dir(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        #[cfg(not(windows))]
        fs::remove_file(path)?;
    } else if metadata.file_type().is_dir() {
        for entry in fs::read_dir(path)? {
            remove_path_counted(&entry?.path(), phase)?;
        }
        fs::remove_dir(path)?;
    } else {
        fs::remove_file(path)?;
    }
    phase.advance();
    Ok(true)
}

pub fn remove_empty_directory(path: &Path) -> io::Result<bool> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !metadata.file_type().is_dir() || is_link(&metadata) {
        return Ok(false);
    }
    match fs::remove_dir(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn copy_dir(source: &Path, destination: &Path, phase: &crate::progress::Phase) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if is_link(&entry.path().symlink_metadata()?) {
            return Err(io::Error::other(format!(
                "helper copies cannot contain links: {}",
                entry.path().display()
            )));
        }
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target, phase)?;
        } else {
            fs::copy(entry.path(), target)?;
            phase.advance();
        }
    }
    phase.advance();
    Ok(())
}

#[cfg(windows)]
fn create_directory_junction(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let command = format!(
        r#"/D /C mklink /J "{}" "{}""#,
        destination.display(),
        source.display()
    );
    let output = Command::new("cmd").raw_arg(command).output()?;
    if output.status.success() {
        return Ok(());
    }

    let message = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::other(format!(
        "mklink failed for {}: {}",
        destination.display(),
        message.trim()
    )))
}
