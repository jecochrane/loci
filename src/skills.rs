//! Offline installation of the bundled workspace creation skill.

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Component, Path, PathBuf},
    str::FromStr,
};

use serde::Serialize;
use thiserror::Error;

use crate::{helpers, persistence};

pub const SKILL: &str = include_str!("../skills/loci/SKILL.md");
const CLAUDE_SKILL: &str = include_str!("../skills/loci/CLAUDE.md");
const CODEX_SKILL: &str = include_str!("../skills/loci/CODEX.md");
pub const SKILL_NAME: &str = "loci";
/// Name used before 1.0.2. Installs under it would load as a duplicate skill.
pub const LEGACY_SKILL_NAME: &str = "loci-create";

fn skill_content(agent: SkillAgent) -> &'static str {
    match agent {
        SkillAgent::Copilot => SKILL,
        SkillAgent::Claude => CLAUDE_SKILL,
        SkillAgent::Codex => CODEX_SKILL,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillAgent {
    Copilot,
    Claude,
    Codex,
}

impl SkillAgent {
    pub const ALL: [Self; 3] = [Self::Copilot, Self::Claude, Self::Codex];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Copilot => "copilot",
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn destination(self, home: &Path) -> PathBuf {
        let directory = match self {
            Self::Copilot => ".copilot",
            Self::Claude => ".claude",
            Self::Codex => ".agents",
        };
        home.join(directory)
            .join("skills")
            .join(SKILL_NAME)
            .join("SKILL.md")
    }
}

impl FromStr for SkillAgent {
    type Err = SkillError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|agent| agent.as_str() == value)
            .ok_or_else(|| SkillError::UnknownAgent(value.into()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallStatus {
    Installed,
    Unchanged,
    Updated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallResult {
    pub agent: SkillAgent,
    pub destination: PathBuf,
    pub status: InstallStatus,
}

#[derive(Debug, Error)]
pub enum SkillError {
    #[error("skill installation requires an existing absolute home directory: {0}")]
    InvalidHome(PathBuf),
    #[error("select at least one agent for skill installation")]
    NoTargets,
    #[error("unknown skill agent '{0}'; expected copilot, claude, or codex")]
    UnknownAgent(String),
    #[error("refusing unsafe skill path (link, reparse point, or unexpected file type): {0}")]
    UnsafePath(PathBuf),
    #[error("skill differs at {0}; use --force to replace it")]
    Conflict(PathBuf),
    #[error("cannot {operation} {path}: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{cause}; rollback incomplete: {failures:?}")]
    Rollback {
        #[source]
        cause: Box<SkillError>,
        failures: Vec<RollbackFailure>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct RollbackFailure {
    pub destination: PathBuf,
    pub message: String,
}

struct Prepared {
    result: InstallResult,
    original: Option<Vec<u8>>,
    content: &'static str,
}

fn io_error(operation: &'static str, path: &Path, source: io::Error) -> SkillError {
    SkillError::Io {
        operation,
        path: path.to_path_buf(),
        source,
    }
}

/// Install into explicit personal roots without requiring an agent executable.
///
/// All targets are checked before changing any skill bytes. Paths are rechecked
/// before each write and rollback rather than trusting only the initial preflight.
pub fn install(
    home: &Path,
    agents: &[SkillAgent],
    force: bool,
) -> Result<Vec<InstallResult>, SkillError> {
    install_with(home, agents, force, persistence::atomic_write)
}

fn install_with(
    home: &Path,
    agents: &[SkillAgent],
    force: bool,
    mut write: impl FnMut(&Path, &[u8]) -> io::Result<()>,
) -> Result<Vec<InstallResult>, SkillError> {
    if agents.is_empty() {
        return Err(SkillError::NoTargets);
    }
    if !home.is_absolute()
        || home
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(SkillError::InvalidHome(home.into()));
    }
    let home = match fs::canonicalize(home) {
        Ok(home) => home,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(SkillError::InvalidHome(home.into()));
        }
        Err(error) => return Err(io_error("resolve home directory", home, error)),
    };
    let home = crate::paths::normalize_extended_path(&home);
    check_path(&home, true)?;
    match fs::symlink_metadata(&home) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(SkillError::InvalidHome(home)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(SkillError::InvalidHome(home));
        }
        Err(error) => return Err(io_error("inspect home directory", &home, error)),
    }

    let mut seen = BTreeSet::new();
    let targets: Vec<_> = agents
        .iter()
        .copied()
        .filter(|agent| seen.insert(*agent))
        .map(|agent| (agent, agent.destination(&home), skill_content(agent)))
        .collect();
    let mut lock_paths = targets
        .iter()
        .map(|(_, destination, _)| destination.clone())
        .collect::<Vec<_>>();
    lock_paths.sort();
    lock_paths.dedup();
    let _locks = lock_paths
        .iter()
        .map(|path| {
            crate::locking::acquire(path)
                .map_err(|error| io_error("lock skill destination", path, error))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut prepared = Vec::new();
    for (agent, destination, content) in targets {
        check_destination(&destination)?;
        let original = match fs::read(&destination) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error("read skill", &destination, error)),
        };
        let status = match original.as_deref() {
            Some(bytes) if bytes == content.as_bytes() => InstallStatus::Unchanged,
            Some(_) if !force => return Err(SkillError::Conflict(destination)),
            Some(_) => InstallStatus::Updated,
            None => InstallStatus::Installed,
        };
        if status == InstallStatus::Updated {
            let metadata = fs::metadata(&destination)
                .map_err(|error| io_error("inspect skill permissions", &destination, error))?;
            if metadata.permissions().readonly() {
                return Err(io_error(
                    "replace read-only skill",
                    &destination,
                    io::Error::new(io::ErrorKind::PermissionDenied, "destination is read-only"),
                ));
            }
        }
        prepared.push(Prepared {
            result: InstallResult {
                agent,
                destination,
                status,
            },
            original,
            content,
        });
    }

    let mut written = Vec::new();
    for item in &prepared {
        if item.result.status == InstallStatus::Unchanged {
            continue;
        }
        let destination = &item.result.destination;
        let result = check_destination(destination).and_then(|()| {
            let current = match fs::read(destination) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(io_error("recheck skill", destination, error)),
            };
            if current != item.original {
                return Err(SkillError::Conflict(destination.clone()));
            }
            write(destination, item.content.as_bytes())
                .map_err(|error| io_error("write skill", destination, error))
        });
        if let Err(cause) = result {
            let failures = rollback(&written, &mut write);
            return if failures.is_empty() {
                Err(cause)
            } else {
                Err(SkillError::Rollback {
                    cause: Box::new(cause),
                    failures,
                })
            };
        }
        written.push(item);
    }
    Ok(prepared.into_iter().map(|item| item.result).collect())
}

/// Skill directories under the previous name for the selected agents. They are
/// reported, never removed, because they may contain the user's own changes.
pub fn legacy_directories(home: &Path, agents: &[SkillAgent]) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    agents
        .iter()
        .filter_map(|agent| {
            let skills = agent.destination(home).parent()?.parent()?.to_path_buf();
            let legacy = skills.join(LEGACY_SKILL_NAME);
            (legacy.is_dir() && seen.insert(legacy.clone())).then_some(legacy)
        })
        .collect()
}

fn rollback(
    written: &[&Prepared],
    write: &mut impl FnMut(&Path, &[u8]) -> io::Result<()>,
) -> Vec<RollbackFailure> {
    let mut failures = Vec::new();
    for item in written.iter().rev() {
        let destination = &item.result.destination;
        let result = (|| {
            check_destination(destination)?;
            let current = match fs::read(destination) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => {
                    return Err(io_error("read skill during rollback", destination, error))
                }
            };
            if current == item.original {
                return Ok(());
            }
            if current.as_deref() != Some(item.content.as_bytes()) {
                return Err(SkillError::Conflict(destination.clone()));
            }
            match &item.original {
                Some(bytes) => write(destination, bytes),
                None => fs::remove_file(destination),
            }
            .map_err(|error| io_error("roll back skill", destination, error))
        })();
        if let Err(error) = result {
            failures.push(RollbackFailure {
                destination: destination.clone(),
                message: error.to_string(),
            });
        }
    }
    failures
}

fn check_destination(path: &Path) -> Result<(), SkillError> {
    check_path(path, false)
}

fn check_path(path: &Path, directory: bool) -> Result<(), SkillError> {
    let mut ancestors: Vec<_> = path.ancestors().collect();
    ancestors.reverse();
    for ancestor in ancestors {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                let must_be_directory = ancestor != path || directory;
                if helpers::is_link(&metadata)
                    || (must_be_directory && !metadata.is_dir())
                    || (!must_be_directory && !metadata.is_file())
                {
                    return Err(SkillError::UnsafePath(ancestor.into()));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error("inspect skill path", ancestor, error)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        fs::create_dir_all("target").unwrap();
        tempfile::Builder::new()
            .prefix("skills test ")
            .tempdir_in(fs::canonicalize("target").unwrap())
            .unwrap()
    }

    fn put(home: &Path, agent: SkillAgent, bytes: &[u8]) -> PathBuf {
        let path = agent.destination(home);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn bundled_skill_has_standard_frontmatter_and_copilot_relay_instructions() {
        let normalized = SKILL.replace("\r\n", "\n");
        assert!(normalized.starts_with("---\nname: loci\ndescription: "));
        assert!(normalized.contains("\n---\n"));
        assert!(normalized.contains("\nlicense: MIT\n"));
        assert!(SKILL.contains("loci.exe config list"));
        assert!(SKILL.contains("loci.exe new <NAME> --no-open"));
        assert!(SKILL.contains("copilot --session-id=<agent_session_id>"));
        assert!(SKILL.contains("--resume=<agent_session_id>"));
    }

    #[test]
    fn every_skill_variant_covers_multi_workspace_coordination() {
        for agent in [SkillAgent::Copilot, SkillAgent::Claude, SkillAgent::Codex] {
            let content = skill_content(agent);
            for expected in [
                "## Coordinating multiple workspaces",
                "get --detailed --json",
                "Relay changes instead of making them",
                "Read-only inspection",
                "Do not commit or push",
            ] {
                assert!(content.contains(expected), "{agent:?} missing {expected}");
            }
        }
        assert!(SKILL.contains("Fan out independent tasks"));
        assert!(SKILL.contains("Consolidate."));
        for agent in [SkillAgent::Claude, SkillAgent::Codex] {
            assert!(skill_content(agent).contains("loci open <NAME> --new-window"));
        }
    }

    #[test]
    fn each_agent_installs_exact_bytes_then_is_unchanged() {
        let home = fixture();
        let canonical_home =
            crate::paths::normalize_extended_path(&fs::canonicalize(home.path()).unwrap());
        for (agent, directory) in SkillAgent::ALL
            .into_iter()
            .zip([".copilot", ".claude", ".agents"])
        {
            let destination = canonical_home
                .join(directory)
                .join("skills")
                .join(SKILL_NAME)
                .join("SKILL.md");
            let installed = install(home.path(), &[agent], false).unwrap();
            assert_eq!(installed[0].destination, destination);
            assert_eq!(installed[0].status, InstallStatus::Installed);
            assert_eq!(
                fs::read(&destination).unwrap(),
                skill_content(agent).as_bytes()
            );
            let modified = fs::metadata(&destination).unwrap().modified().unwrap();
            let unchanged = install(home.path(), &[agent], false).unwrap();
            assert_eq!(unchanged[0].status, InstallStatus::Unchanged);
            assert_eq!(
                fs::metadata(&destination).unwrap().modified().unwrap(),
                modified
            );
            assert_eq!(
                serde_json::to_value(&unchanged).unwrap()[0]["agent"],
                agent.as_str()
            );
        }
    }

    #[test]
    fn conflict_and_force_preserve_other_files() {
        let home = fixture();
        let path = put(home.path(), SkillAgent::Copilot, b"local customization\r\n");
        let other = path.with_file_name("notes.txt");
        fs::write(&other, b"unrelated").unwrap();
        assert!(matches!(
            install(home.path(), &[SkillAgent::Copilot], false),
            Err(SkillError::Conflict(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"local customization\r\n");
        let result = install(home.path(), &[SkillAgent::Copilot], true).unwrap();
        assert_eq!(result[0].status, InstallStatus::Updated);
        assert_eq!(fs::read(path).unwrap(), SKILL.as_bytes());
        assert_eq!(fs::read(other).unwrap(), b"unrelated");
    }

    #[test]
    fn all_preflights_conflicts_before_writing() {
        let home = fixture();
        let path = put(home.path(), SkillAgent::Codex, b"custom");
        assert!(matches!(
            install(home.path(), &SkillAgent::ALL, false),
            Err(SkillError::Conflict(_))
        ));
        assert!(!SkillAgent::Copilot.destination(home.path()).exists());
        assert!(!SkillAgent::Claude.destination(home.path()).exists());
        assert_eq!(fs::read(path).unwrap(), b"custom");
        assert_eq!(
            install(home.path(), &SkillAgent::ALL, true).unwrap().len(),
            3
        );
    }

    #[test]
    fn installation_does_not_create_workspace_lock_sidecars() {
        let home = fixture();
        let result = install_with(home.path(), &SkillAgent::ALL, false, |path, bytes| {
            for agent in SkillAgent::ALL {
                assert!(!agent
                    .destination(home.path())
                    .with_file_name(".SKILL.md.lock")
                    .exists());
            }
            persistence::atomic_write(path, bytes)
        });
        assert_eq!(result.unwrap().len(), 3);
        for agent in SkillAgent::ALL {
            assert_eq!(
                fs::read_dir(agent.destination(home.path()).parent().unwrap())
                    .unwrap()
                    .count(),
                1
            );
        }
    }

    #[test]
    fn rollback_restores_exact_bytes_and_removes_only_new_skill() {
        let home = fixture();
        let canonical_home =
            crate::paths::normalize_extended_path(&fs::canonicalize(home.path()).unwrap());
        let old = b" \r\nlocal bytes\x00";
        let copilot = put(&canonical_home, SkillAgent::Copilot, old);
        let claude = SkillAgent::Claude.destination(&canonical_home);
        fs::create_dir_all(claude.parent().unwrap()).unwrap();
        let unrelated = claude.with_file_name("user.txt");
        fs::write(&unrelated, b"keep").unwrap();
        let codex = SkillAgent::Codex.destination(&canonical_home);
        let error = install_with(home.path(), &SkillAgent::ALL, true, |path, bytes| {
            if path == codex {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected"));
            }
            persistence::atomic_write(path, bytes)
        })
        .unwrap_err();
        assert!(matches!(error, SkillError::Io { .. }));
        assert_eq!(fs::read(copilot).unwrap(), old);
        assert!(!claude.exists());
        assert!(!codex.exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
        assert!(!claude.with_file_name(".SKILL.md.lock").exists());
    }

    #[test]
    fn incomplete_rollback_reports_destination_and_original_error() {
        let home = fixture();
        let canonical_home =
            crate::paths::normalize_extended_path(&fs::canonicalize(home.path()).unwrap());
        let copilot = put(&canonical_home, SkillAgent::Copilot, b"old");
        let mut calls = 0;
        let error = install_with(home.path(), &SkillAgent::ALL, true, |path, bytes| {
            calls += 1;
            if calls >= 2 {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected"));
            }
            persistence::atomic_write(path, bytes)
        })
        .unwrap_err();
        assert!(error.to_string().contains("rollback incomplete"));
        match error {
            SkillError::Rollback { cause, failures } => {
                assert!(matches!(*cause, SkillError::Io { .. }));
                assert_eq!(failures.len(), 1);
                assert_eq!(failures[0].destination, copilot);
            }
            other => panic!("{other}"),
        }
    }

    #[test]
    fn rollback_does_not_replace_external_edits() {
        let home = fixture();
        let copilot = put(home.path(), SkillAgent::Copilot, b"old");
        let mut calls = 0;
        let error = install_with(home.path(), &SkillAgent::ALL, true, |path, bytes| {
            calls += 1;
            if calls == 2 {
                fs::write(&copilot, b"concurrent edit")?;
                return Err(io::Error::other("injected"));
            }
            persistence::atomic_write(path, bytes)
        })
        .unwrap_err();
        assert!(matches!(error, SkillError::Rollback { .. }));
        assert_eq!(fs::read(copilot).unwrap(), b"concurrent edit");
    }

    #[test]
    fn destination_changed_after_preflight_is_not_overwritten() {
        let home = fixture();
        let claude = SkillAgent::Claude.destination(home.path());
        let mut calls = 0;
        let error = install_with(home.path(), &SkillAgent::ALL, false, |path, bytes| {
            calls += 1;
            if calls == 1 {
                fs::create_dir_all(claude.parent().unwrap())?;
                fs::write(&claude, b"concurrent edit")?;
            }
            persistence::atomic_write(path, bytes)
        })
        .unwrap_err();
        assert!(matches!(error, SkillError::Conflict(_)));
        assert!(!SkillAgent::Copilot.destination(home.path()).exists());
        assert_eq!(fs::read(claude).unwrap(), b"concurrent edit");
    }

    #[test]
    fn invalid_home_targets_and_agent_are_rejected_without_creation() {
        let home = fixture();
        let missing = home.path().join("missing");
        for path in [Path::new(""), Path::new("relative"), &missing] {
            assert!(matches!(
                install(path, &SkillAgent::ALL, false),
                Err(SkillError::InvalidHome(_))
            ));
        }
        assert!(!missing.exists());
        assert!(matches!(
            install(home.path(), &[], false),
            Err(SkillError::NoTargets)
        ));
        assert!(matches!(
            "unknown".parse::<SkillAgent>(),
            Err(SkillError::UnknownAgent(_))
        ));
        assert_eq!("claude".parse::<SkillAgent>().unwrap(), SkillAgent::Claude);
    }

    #[cfg(unix)]
    #[test]
    fn home_alias_is_resolved_before_managed_paths_are_checked() {
        use std::os::unix::fs::symlink;

        let root = fixture();
        let home = root.path().join("home");
        let alias = root.path().join("home-alias");
        fs::create_dir(&home).unwrap();
        symlink(&home, &alias).unwrap();

        let installed = install(&alias, &[SkillAgent::Copilot], false).unwrap();
        assert!(crate::paths::same_identity(
            &installed[0].destination,
            &SkillAgent::Copilot.destination(&home)
        )
        .unwrap());
        assert_eq!(
            fs::read(SkillAgent::Copilot.destination(&home)).unwrap(),
            SKILL.as_bytes()
        );
    }

    #[test]
    fn duplicate_targets_are_installed_once() {
        let home = fixture();
        assert_eq!(
            install(
                home.path(),
                &[SkillAgent::Claude, SkillAgent::Claude],
                false
            )
            .unwrap()
            .len(),
            1
        );
    }

    #[test]
    fn non_file_destination_and_non_directory_ancestor_are_rejected() {
        let home = fixture();
        let path = SkillAgent::Copilot.destination(home.path());
        fs::create_dir_all(&path).unwrap();
        assert!(matches!(
            install(home.path(), &[SkillAgent::Copilot], true),
            Err(SkillError::UnsafePath(_))
        ));
        fs::write(home.path().join(".claude"), b"not a directory").unwrap();
        assert!(matches!(
            install(home.path(), &[SkillAgent::Claude], true),
            Err(SkillError::UnsafePath(_))
        ));
    }

    #[test]
    fn read_only_conflict_fails_before_any_writes_but_identical_succeeds() {
        let home = fixture();
        let path = put(home.path(), SkillAgent::Codex, b"old");
        let original = fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly.clone()).unwrap();
        let result = install(home.path(), &SkillAgent::ALL, true);
        fs::set_permissions(&path, original.clone()).unwrap();
        assert!(matches!(
            result,
            Err(SkillError::Io { source, .. }) if source.kind() == io::ErrorKind::PermissionDenied
        ));
        assert!(!SkillAgent::Copilot.destination(home.path()).exists());
        fs::write(&path, CODEX_SKILL).unwrap();
        fs::set_permissions(&path, readonly).unwrap();
        let result = install(home.path(), &[SkillAgent::Codex], false);
        fs::set_permissions(&path, original).unwrap();
        assert_eq!(result.unwrap()[0].status, InstallStatus::Unchanged);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_ancestors_and_destination_are_rejected() {
        use std::os::unix::fs::symlink;
        for kind in ["ancestor", "destination", "dangling"] {
            let home = fixture();
            let outside = home.path().join("outside");
            fs::create_dir(&outside).unwrap();
            let original = outside.join("original");
            fs::write(&original, b"outside bytes").unwrap();
            let path = SkillAgent::Copilot.destination(home.path());
            let (source, link) = match kind {
                "ancestor" => (outside.clone(), home.path().join(".copilot")),
                "dangling" => (outside.join("missing"), path.clone()),
                _ => (original.clone(), path.clone()),
            };
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(source, link).unwrap();
            assert!(matches!(
                install(home.path(), &[SkillAgent::Copilot], true),
                Err(SkillError::UnsafePath(_))
            ));
            assert_eq!(fs::read(original).unwrap(), b"outside bytes");
        }
    }

    #[cfg(windows)]
    #[test]
    fn junction_ancestor_and_destination_are_rejected() {
        for kind in ["ancestor", "destination"] {
            let home = fixture();
            let outside = home.path().join("outside");
            fs::create_dir(&outside).unwrap();
            let destination = SkillAgent::Copilot.destination(home.path());
            let link = match kind {
                "ancestor" => home.path().join(".copilot"),
                _ => destination,
            };
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&outside)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            let result = install(home.path(), &[SkillAgent::Copilot], true);
            fs::remove_dir(link).unwrap();
            assert!(matches!(result, Err(SkillError::UnsafePath(_))));
            assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
        }
    }

    #[cfg(windows)]
    #[test]
    fn late_windows_replacement_failure_restores_earlier_writes() {
        use std::os::windows::fs::OpenOptionsExt;
        let home = fixture();
        let copilot = put(home.path(), SkillAgent::Copilot, b"copilot original");
        let codex = put(home.path(), SkillAgent::Codex, b"codex original");
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&codex)
            .unwrap();
        let result = install(home.path(), &SkillAgent::ALL, true);
        drop(handle);
        assert!(matches!(result, Err(SkillError::Io { .. })));
        assert_eq!(fs::read(copilot).unwrap(), b"copilot original");
        assert_eq!(fs::read(codex).unwrap(), b"codex original");
        assert!(!SkillAgent::Claude.destination(home.path()).exists());
    }
}
