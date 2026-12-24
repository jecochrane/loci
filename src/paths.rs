//! Platform-aware path discovery.

use directories::ProjectDirs;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn config_directory() -> Option<PathBuf> {
    ProjectDirs::from("", "", "LOCI").map(|dirs| dirs.config_dir().to_path_buf())
}

/// Convert Windows extended-length paths before passing them to external tools.
pub fn normalize_extended_path(path: &Path) -> PathBuf {
    let value = path.to_string_lossy();
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    PathBuf::from(value.strip_prefix(r"\\?\").unwrap_or(&value))
}

pub fn validate_component(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name != "."
        && name != ".."
        && Path::new(name).file_name().is_some_and(|v| v == name)
        && !name.contains(['/', '\\'])
        && !name.ends_with('.')
        && !name.ends_with(' ')
}

pub fn workspace_path(name: &str, root: &Path) -> io::Result<PathBuf> {
    if !validate_component(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "workspace name must be one directory component",
        ));
    }
    let root = canonicalize_allow_missing(root)?;
    let path = root.join(name);
    reject_redirect(&path)?;
    let parent = canonicalize_allow_missing(path.parent().unwrap_or(&root))?;
    if parent != root {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "workspace path escapes configured work root",
        ));
    }

    Ok(normalize_extended_path(&path))
}

/// Resolve a path to a stable filesystem identity while allowing missing
/// descendants. Existing prefixes are canonicalized so platform aliases such
/// as macOS `/var` and Windows short names compare consistently.
pub fn identity(path: &Path) -> io::Result<PathBuf> {
    canonicalize_allow_missing(path).map(|path| normalize_extended_path(&path))
}

pub fn same_identity(left: &Path, right: &Path) -> io::Result<bool> {
    let left = identity(left)?;
    let right = identity(right)?;
    Ok(if cfg!(windows) {
        left.to_string_lossy()
            .replace('/', "\\")
            .eq_ignore_ascii_case(&right.to_string_lossy().replace('/', "\\"))
    } else {
        left == right
    })
}

pub fn identity_within(path: &Path, root: &Path) -> io::Result<bool> {
    let path = identity(path)?;
    let root = identity(root)?;
    if cfg!(windows) {
        let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let root = root.to_string_lossy().replace('/', "\\").to_lowercase();
        let prefix = if root.ends_with('\\') {
            root.clone()
        } else {
            format!("{root}\\")
        };
        Ok(path == root || path.starts_with(&prefix))
    } else {
        Ok(path.starts_with(root))
    }
}

/// Validate a managed directory without following a junction or symbolic link.
pub fn reject_redirect(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if crate::helpers::is_link(&metadata) => Err(io::Error::other(format!(
            "refusing redirected managed path: {}",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(crate) fn canonicalize_allow_missing(path: &Path) -> io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut missing = Vec::new();
    let mut current = absolute.as_path();
    while !current.exists() {
        missing.push(
            current
                .file_name()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing path"))?
                .to_os_string(),
        );
        current = current
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing path"))?;
    }
    let mut resolved = fs::canonicalize(current)?;
    for part in missing.iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_extended_drive_path() {
        assert_eq!(
            normalize_extended_path(Path::new(r"\\?\C:\work\demo")),
            PathBuf::from(r"C:\work\demo")
        );
    }

    #[test]
    fn normalize_extended_unc_path() {
        assert_eq!(
            normalize_extended_path(Path::new(r"\\?\UNC\server\share\demo")),
            PathBuf::from(r"\\server\share\demo")
        );
    }

    #[test]
    fn relative_work_root_is_resolved_from_current_directory() {
        let root =
            PathBuf::from("target").join(format!("loci-relative-root-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let workspace = workspace_path("demo", &root).unwrap();
        assert!(workspace.is_absolute());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn identity_resolves_existing_aliases_and_missing_descendants() {
        let root = tempfile::tempdir().unwrap();
        let canonical = fs::canonicalize(root.path()).unwrap();
        assert!(same_identity(root.path(), &canonical).unwrap());
        assert!(same_identity(
            &root.path().join("missing").join("child"),
            &canonical.join("missing").join("child")
        )
        .unwrap());
        assert!(identity_within(&root.path().join("missing").join("child"), &canonical).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn identity_resolves_directory_symlink_aliases() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        let alias = root.path().join("alias");
        fs::create_dir(&target).unwrap();
        symlink(&target, &alias).unwrap();

        assert!(same_identity(&alias.join("missing"), &target.join("missing")).unwrap());
        assert!(identity_within(&alias.join("missing"), &target).unwrap());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn identity_treats_var_and_private_var_as_equivalent() {
        assert!(same_identity(Path::new("/var"), Path::new("/private/var")).unwrap());
        assert!(identity_within(
            Path::new("/var/folders/loci-missing"),
            Path::new("/private/var")
        )
        .unwrap());
    }
}
