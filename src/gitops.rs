//! Git repository and worktree operations.

use std::{
    path::{Path, PathBuf},
    process::Command,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GitError {
    #[error("git command failed: {command}: {detail}")]
    Command { command: String, detail: String },
    #[error("worktree is dirty; force is required: {0}")]
    Dirty(PathBuf),
}
pub type Result<T> = std::result::Result<T, GitError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleWorktree {
    pub repository: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
}

/// A branch that a caller asked to delete, but that was left alone because
/// deleting it automatically was not judged safe: it either has no
/// configured upstream, or it has commits that are not present on its
/// upstream. `unpushed_commits` is `None` when there is no upstream at all,
/// or `Some(count)` with `count > 0` when the branch is ahead of its
/// upstream by that many commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingBranchDeletion {
    pub repository: PathBuf,
    pub branch: String,
    pub unpushed_commits: Option<u32>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BranchActionOutcome {
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BranchCleanupOutcome {
    pub repository: PathBuf,
    pub branch: String,
    pub base_ref: Option<String>,
    pub local: BranchActionOutcome,
    pub remote: BranchActionOutcome,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorktreeMove {
    pub original: PathBuf,
    pub staged: PathBuf,
    common: PathBuf,
    administrative_files: Vec<(PathBuf, Vec<u8>)>,
    submodules: Vec<(PathBuf, PathBuf, Vec<u8>)>,
}

impl WorktreeMove {
    pub(crate) fn validate_removal_scope(&self, common: &Path, admin: &Path) -> Result<()> {
        let safe = same_path(&git_path(&self.common), &git_path(common))
            && admin.parent().is_some_and(|parent| {
                same_path(&git_path(parent), &git_path(&common.join("worktrees")))
            })
            && self.administrative_files.iter().all(|(path, _)| {
                path == &admin.join("gitdir")
                    || self
                        .submodules
                        .iter()
                        .any(|(_, module, _)| path == &module.join("config"))
            })
            && self.submodules.iter().all(|(relative, module, _)| {
                !relative.as_os_str().is_empty()
                    && relative
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_)))
                    && module.starts_with(admin)
                    && module != admin
            });
        if !safe {
            return Err(move_io(std::io::Error::other(
                "invalid worktree recovery administration",
            )));
        }
        for (path, _) in &self.administrative_files {
            for parent in path.ancestors().take_while(|parent| *parent != common) {
                crate::paths::reject_redirect(parent).map_err(move_io)?;
            }
        }
        Ok(())
    }

    pub fn prepare(original: &Path, staged: &Path) -> Result<Self> {
        let common = PathBuf::from(run(
            original,
            &[
                "rev-parse".into(),
                "--path-format=absolute".into(),
                "--git-common-dir".into(),
            ],
        )?);
        let admin = PathBuf::from(run(
            original,
            &["rev-parse".into(), "--absolute-git-dir".into()],
        )?);
        let mut plan = Self {
            original: original.into(),
            staged: staged.into(),
            common,
            administrative_files: Vec::new(),
            submodules: Vec::new(),
        };
        let gitdir = admin.join("gitdir");
        crate::paths::reject_redirect(&gitdir).map_err(move_io)?;
        plan.administrative_files
            .push((gitdir.clone(), std::fs::read(&gitdir).map_err(move_io)?));
        for (relative, module_admin) in initialized_submodules(original)? {
            if !module_admin.starts_with(&admin) {
                return Err(move_io(std::io::Error::other(format!(
                    "cannot safely stage shared or external submodule administration at {}; deinitialize the submodule explicitly before retrying",
                    module_admin.display()
                ))));
            }
            let gitfile = original.join(&relative).join(".git");
            crate::paths::reject_redirect(&gitfile).map_err(move_io)?;
            if !gitfile.is_file() {
                return Err(move_io(std::io::Error::other(format!(
                    "embedded submodule Git directories cannot be staged safely: {}; run git submodule absorbgitdirs explicitly before retrying",
                    gitfile.display()
                ))));
            }
            let config = module_admin.join("config");
            crate::paths::reject_redirect(&config).map_err(move_io)?;
            plan.administrative_files
                .push((config.clone(), std::fs::read(&config).map_err(move_io)?));
            plan.submodules.push((
                relative,
                module_admin,
                std::fs::read(gitfile).map_err(move_io)?,
            ));
        }
        Ok(plan)
    }

    pub fn execute(&self) -> Result<()> {
        std::fs::rename(&self.original, &self.staged).map_err(move_io)?;
        for (relative, admin, _) in &self.submodules {
            let checkout = self.staged.join(relative);
            crate::persistence::atomic_write(
                &checkout.join(".git"),
                format!("gitdir: {}\n", git_path(admin)).as_bytes(),
            )
            .map_err(move_io)?;
            run(
                &self.common,
                &[
                    "config".into(),
                    "--file".into(),
                    git_path(&admin.join("config")),
                    "core.worktree".into(),
                    git_path(&checkout),
                ],
            )?;
        }
        run(
            &self.common,
            &["worktree".into(), "repair".into(), git_path(&self.staged)],
        )?;
        Ok(())
    }

    pub fn restore(&self) -> Result<()> {
        if self.staged.exists() {
            if self.original.symlink_metadata().is_ok() {
                return Err(move_io(std::io::Error::other(format!(
                    "restore destination exists: {}",
                    self.original.display()
                ))));
            }
            std::fs::rename(&self.staged, &self.original).map_err(move_io)?;
        }
        for (path, bytes) in &self.administrative_files {
            if std::fs::read(path).ok().as_ref() != Some(bytes) {
                crate::persistence::atomic_write(path, bytes).map_err(move_io)?;
            }
        }
        for (relative, _, bytes) in &self.submodules {
            crate::persistence::atomic_write(&self.original.join(relative).join(".git"), bytes)
                .map_err(move_io)?;
        }
        run(
            &self.common,
            &["worktree".into(), "repair".into(), git_path(&self.original)],
        )?;
        Ok(())
    }
}

fn move_io(error: std::io::Error) -> GitError {
    GitError::Command {
        command: "reversible worktree staging".into(),
        detail: error.to_string(),
    }
}

fn initialized_submodules(worktree: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    fn visit(root: &Path, relative: &Path, result: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
        let repository = root.join(relative);
        let modules = repository.join(".gitmodules");
        if !modules.exists() {
            return Ok(());
        }
        crate::paths::reject_redirect(&modules).map_err(move_io)?;
        let values = run(
            &repository,
            &[
                "config".into(),
                "--file".into(),
                git_path(&modules),
                "--null".into(),
                "--list".into(),
            ],
        )?;
        for record in values.split('\0') {
            let Some((key, value)) = record.split_once('\n') else {
                continue;
            };
            if !key.starts_with("submodule.") || !key.ends_with(".path") {
                continue;
            }
            let path = Path::new(value);
            if path.is_absolute()
                || path
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                return Err(move_io(std::io::Error::other(
                    "unsafe submodule path in .gitmodules",
                )));
            }
            let child = relative.join(path);
            let checkout = root.join(&child);
            let mut current = checkout.as_path();
            while current != root {
                crate::paths::reject_redirect(current).map_err(move_io)?;
                current = current.parent().ok_or_else(|| {
                    move_io(std::io::Error::other("submodule path escapes checkout"))
                })?;
            }
            if !checkout.join(".git").exists() {
                continue;
            }
            let admin = PathBuf::from(run(
                &checkout,
                &["rev-parse".into(), "--absolute-git-dir".into()],
            )?);
            result.push((child.clone(), admin));
            visit(root, &child, result)?;
        }
        Ok(())
    }
    let mut result = Vec::new();
    visit(worktree, Path::new(""), &mut result)?;
    Ok(result)
}

enum BranchDeletionOutcome {
    Deleted,
    NoUpstream,
    Unpushed(u32),
}

fn git_path(path: &Path) -> String {
    crate::paths::normalize_extended_path(path)
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn source_repository_path(common: &Path) -> PathBuf {
    if common
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
    {
        common.parent().unwrap_or(common).to_path_buf()
    } else {
        common.to_path_buf()
    }
}

fn same_path(left: &str, right: &str) -> bool {
    let left_path = Path::new(left);
    let right_path = Path::new(right);
    if left_path.is_absolute() && right_path.is_absolute() {
        if let Ok(same) = crate::paths::same_identity(left_path, right_path) {
            return same;
        }
    }
    let left = left.replace('/', "\\");
    let right = right.replace('/', "\\");
    if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}
fn git_command(repository: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(git_path(repository));
    // Callers also pass verified Git administration directories. Select them
    // explicitly rather than relying on implicit bare-repository discovery.
    if repository.join("HEAD").is_file()
        && repository.join("config").is_file()
        && repository.join("objects").is_dir()
        && !repository.join(".git").exists()
    {
        command.arg("--git-dir").arg(git_path(repository));
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    command
}

fn run(repository: &Path, args: &[String]) -> Result<String> {
    let output = git_command(repository)
        .args(args)
        .output()
        .map_err(|e| GitError::Command {
            command: format!("git {}", args.join(" ")),
            detail: e.to_string(),
        })?;
    if !output.status.success() {
        return Err(GitError::Command {
            command: format!("git {}", args.join(" ")),
            detail: String::from_utf8_lossy(&output.stderr).trim().into(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}
pub fn is_repository(path: &Path) -> bool {
    run(path, &["rev-parse".into(), "--is-inside-work-tree".into()]).is_ok()
}

pub fn stale_worktrees(code_root: &Path, work_root: &Path) -> Vec<StaleWorktree> {
    let Ok(work_root) = std::fs::canonicalize(work_root) else {
        return Vec::new();
    };
    let work_root = crate::paths::normalize_extended_path(&work_root);
    let Ok(entries) = std::fs::read_dir(code_root) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for entry in entries.flatten() {
        let repository = entry.path();
        if crate::paths::reject_redirect(&repository).is_err()
            || !repository.is_dir()
            || !is_repository_root(&repository)
        {
            continue;
        }
        let Ok(list) = run(
            &repository,
            &["worktree".into(), "list".into(), "--porcelain".into()],
        ) else {
            continue;
        };
        let mut pending_path: Option<PathBuf> = None;
        let mut pending_branch: Option<String> = None;
        for line in list.lines().chain(std::iter::once("")) {
            if let Some(value) = line.strip_prefix("worktree ") {
                if let Some(path) = pending_path.take() {
                    push_if_stale(
                        &mut result,
                        &repository,
                        path,
                        pending_branch.take(),
                        &work_root,
                    );
                }
                pending_path = Some(PathBuf::from(value));
                continue;
            }
            if let Some(value) = line.strip_prefix("branch ") {
                pending_branch = Some(
                    value
                        .strip_prefix("refs/heads/")
                        .unwrap_or(value)
                        .to_owned(),
                );
                continue;
            }
            if line.is_empty() {
                if let Some(path) = pending_path.take() {
                    push_if_stale(
                        &mut result,
                        &repository,
                        path,
                        pending_branch.take(),
                        &work_root,
                    );
                }
            }
        }
    }
    result
}
fn push_if_stale(
    result: &mut Vec<StaleWorktree>,
    repository: &Path,
    path: PathBuf,
    branch: Option<String>,
    work_root: &Path,
) {
    let path = if path.is_absolute() {
        path
    } else {
        repository.join(path)
    };
    if path.starts_with(work_root) && !path.exists() {
        result.push(StaleWorktree {
            repository: repository
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path,
            branch,
            base_ref: None,
        });
    }
}
fn ref_exists(repository: &Path, reference: &str) -> bool {
    run(
        repository,
        &[
            "rev-parse".into(),
            "--verify".into(),
            format!("{reference}^{{commit}}"),
        ],
    )
    .is_ok()
}
fn fetch_origin(repository: &Path) -> Result<()> {
    run(
        repository,
        &["remote".into(), "get-url".into(), "origin".into()],
    )?;
    run(repository, &["fetch".into(), "origin".into()])?;
    let _ = run(
        repository,
        &["remote".into(), "prune".into(), "origin".into()],
    );
    Ok(())
}
pub fn is_expected_worktree(source: &Path, destination: &Path, branch: &str) -> bool {
    is_owned_worktree(source, destination)
        && current_branch(destination).is_some_and(|current| current == branch)
}

/// The branch checked out in `path`, or `None` when HEAD is detached or unreadable.
pub fn current_branch(path: &Path) -> Option<String> {
    run(
        path,
        &[
            "symbolic-ref".into(),
            "--quiet".into(),
            "--short".into(),
            "HEAD".into(),
        ],
    )
    .ok()
}

/// Whether `destination` is a linked worktree registered to `source`, whatever
/// branch it currently has checked out.
pub fn is_owned_worktree(source: &Path, destination: &Path) -> bool {
    if !is_repository_root(source) || !is_linked_worktree(destination) {
        return false;
    }
    let common = |path: &Path| {
        run(
            path,
            &[
                "rev-parse".into(),
                "--path-format=absolute".into(),
                "--git-common-dir".into(),
            ],
        )
    };
    if !common(source)
        .ok()
        .zip(common(destination).ok())
        .is_some_and(|(source, destination)| same_path(&source, &destination))
    {
        return false;
    }
    let listed = run(
        source,
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )
    .unwrap_or_default();
    listed.lines().any(|line| {
        line.strip_prefix("worktree ")
            .is_some_and(|value| same_path(value, &git_path(destination)))
    })
}

pub fn is_repository_root(path: &Path) -> bool {
    crate::paths::reject_redirect(path).is_ok()
        && crate::paths::reject_redirect(&path.join(".git")).is_ok()
        && run(path, &["rev-parse".into(), "--show-toplevel".into()])
            .is_ok_and(|root| same_path(&root, &git_path(path)))
}

/// A Git marker alone does not prove that this directory is a linked checkout.
pub fn is_linked_worktree(path: &Path) -> bool {
    if crate::paths::reject_redirect(path).is_err()
        || crate::paths::reject_redirect(&path.join(".git")).is_err()
        || !path.join(".git").is_file()
        || !is_repository_root(path)
    {
        return false;
    }
    let admin = run(path, &["rev-parse".into(), "--absolute-git-dir".into()]);
    let common = run(
        path,
        &[
            "rev-parse".into(),
            "--path-format=absolute".into(),
            "--git-common-dir".into(),
        ],
    );
    admin.ok().zip(common.ok()).is_some_and(|(admin, common)| {
        let admin = PathBuf::from(admin);
        let common = PathBuf::from(common);
        !same_path(&git_path(&admin), &git_path(&common))
            && admin.parent().is_some_and(|parent| {
                same_path(&git_path(parent), &git_path(&common.join("worktrees")))
            })
            && crate::paths::reject_redirect(&admin).is_ok()
            && crate::paths::reject_redirect(&common).is_ok()
            && crate::paths::reject_redirect(&common.join("worktrees")).is_ok()
            && crate::paths::reject_redirect(&admin.join("gitdir")).is_ok()
            && std::fs::read_to_string(admin.join("gitdir"))
                .is_ok_and(|gitdir| same_path(gitdir.trim(), &git_path(&path.join(".git"))))
    })
}

pub fn has_worktree_registration(source: &Path, destination: &Path) -> Result<bool> {
    Ok(run(
        source,
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )?
    .lines()
    .any(|line| {
        line.strip_prefix("worktree ")
            .is_some_and(|value| same_path(value, &git_path(destination)))
    }))
}

pub fn registered_worktree(source: &Path, destination: &Path, branch: &str) -> Result<bool> {
    let listed = run(
        source,
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )?;
    Ok(listed.split("\n\n").any(|record| {
        record.lines().any(|line| {
            line.strip_prefix("worktree ")
                .is_some_and(|value| same_path(value, &git_path(destination)))
        }) && record
            .lines()
            .any(|line| line == format!("branch refs/heads/{branch}"))
    }))
}

pub fn branch_tip(source: &Path, branch: &str) -> Option<String> {
    run(
        source,
        &[
            "rev-parse".into(),
            "--verify".into(),
            format!("refs/heads/{branch}"),
        ],
    )
    .ok()
}

pub fn rollback_branch(source: &Path, branch: &str, expected: &str) -> Result<()> {
    if branch_tip(source, branch).as_deref() != Some(expected) {
        return Err(GitError::Command {
            command: "rollback branch".into(),
            detail: format!("branch '{branch}' changed since creation; preserving it"),
        });
    }
    let listed = run(
        source,
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )?;
    if listed
        .lines()
        .any(|line| line == format!("branch refs/heads/{branch}"))
    {
        return Err(GitError::Command {
            command: "rollback branch".into(),
            detail: format!("branch '{branch}' remains in use; preserving it"),
        });
    }
    run(
        source,
        &[
            "update-ref".into(),
            "-d".into(),
            format!("refs/heads/{branch}"),
            expected.into(),
        ],
    )
    .map(|_| ())
}

pub fn prepare_worktree_branch(
    source: &Path,
    branch: &str,
    base_ref: Option<&str>,
    fetch: bool,
) -> Result<Option<String>> {
    prepare_worktree_branch_with_progress(
        source,
        branch,
        base_ref,
        fetch,
        &crate::progress::Progress::default(),
    )
}

pub(crate) fn prepare_worktree_branch_with_progress(
    source: &Path,
    branch: &str,
    base_ref: Option<&str>,
    fetch: bool,
    progress: &crate::progress::Progress,
) -> Result<Option<String>> {
    if ref_exists(source, &format!("refs/heads/{branch}")) {
        return Ok(None);
    }
    if fetch {
        let _phase = progress.phase(format!("Fetching {} from origin", source.display()));
        fetch_origin(source)?;
    }
    let remote = format!("refs/remotes/origin/{branch}");
    let tracking = ref_exists(source, &remote);
    let base = if tracking {
        remote
    } else if let Some(base) = base_ref {
        base.into()
    } else if !fetch {
        "HEAD".into()
    } else if ref_exists(source, "refs/remotes/origin/HEAD") {
        "refs/remotes/origin/HEAD".into()
    } else if ref_exists(source, "refs/remotes/origin/main") {
        "refs/remotes/origin/main".into()
    } else {
        return Err(GitError::Command {
            command: "git branch".into(),
            detail: "could not resolve a remote base ref; set --base-ref or use --no-fetch".into(),
        });
    };
    let expected = run(
        source,
        &[
            "rev-parse".into(),
            "--verify".into(),
            format!("{base}^{{commit}}"),
        ],
    )?;
    let mut args = vec!["branch".into()];
    if tracking {
        args.push("--track".into());
    }
    args.extend([
        branch.into(),
        if tracking { base } else { expected.clone() },
    ]);
    run(source, &args)?;
    Ok(Some(expected))
}

pub(crate) fn configured_base_ref(
    source: &Path,
    explicit: Option<&str>,
    fetch: bool,
) -> Result<Option<String>> {
    if let Some(base) = explicit {
        if !ref_exists(source, base) {
            return Err(GitError::Command {
                command: "git rev-parse".into(),
                detail: format!("base ref '{base}' does not resolve to a commit"),
            });
        }
        return Ok(Some(base.to_owned()));
    }
    if ref_exists(source, "refs/remotes/origin/HEAD") {
        return Ok(Some("refs/remotes/origin/HEAD".into()));
    }
    if ref_exists(source, "refs/remotes/origin/main") {
        return Ok(Some("refs/remotes/origin/main".into()));
    }
    if !fetch {
        return Ok(run(
            source,
            &[
                "symbolic-ref".into(),
                "--quiet".into(),
                "--short".into(),
                "HEAD".into(),
            ],
        )
        .ok());
    }
    Ok(None)
}

pub fn add_worktree(
    source: &Path,
    destination: &Path,
    branch: &str,
    base_ref: Option<&str>,
    fetch: bool,
) -> Result<()> {
    if destination.exists() {
        return Ok(());
    }
    let local = ref_exists(source, &format!("refs/heads/{branch}"));
    if !local && fetch {
        fetch_origin(source)?;
    }
    let remote = ref_exists(source, &format!("refs/remotes/origin/{branch}"));
    let mut args = vec!["worktree".into(), "add".into()];
    if local {
        args.extend([git_path(destination), branch.into()]);
    } else if remote {
        args.extend([
            "-b".into(),
            branch.into(),
            git_path(destination),
            format!("origin/{branch}"),
        ]);
    } else if !fetch && base_ref.is_none() {
        args.extend(["-b".into(), branch.into(), git_path(destination)]);
    } else {
        let base = base_ref
            .map(str::to_owned)
            .or_else(|| {
                ref_exists(source, "refs/remotes/origin/HEAD").then(|| "origin/HEAD".into())
            })
            .or_else(|| ref_exists(source, "origin/main").then(|| "origin/main".into()))
            .ok_or_else(|| GitError::Command {
                command: "git worktree add".into(),
                detail: "could not resolve a remote base ref; set --base-ref or use --no-fetch"
                    .into(),
            })?;
        if !ref_exists(source, &base) {
            return Err(GitError::Command {
                command: "git worktree add".into(),
                detail: format!("base ref '{base}' does not resolve to a commit"),
            });
        }
        args.extend(["-b".into(), branch.into(), git_path(destination), base]);
    }
    run(source, &args).map(|_| ())
}
pub fn dirty_worktree_paths(worktree: &Path) -> Result<Vec<PathBuf>> {
    if !worktree.exists() {
        return Ok(Vec::new());
    }
    let mut paths = vec![worktree.to_path_buf()];
    paths.extend(
        initialized_submodules(worktree)?
            .into_iter()
            .map(|(relative, _)| worktree.join(relative)),
    );
    let mut dirty = Vec::new();
    for path in paths {
        if !run(
            &path,
            &["status".into(), "--porcelain".into(), "--ignored".into()],
        )?
        .is_empty()
        {
            dirty.push(path);
        }
    }
    Ok(dirty)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RemovalRepository {
    pub path: PathBuf,
    pub common: PathBuf,
    pub admin: PathBuf,
    pub branch: Option<String>,
    #[serde(default)]
    pub base_ref: Option<String>,
    /// Set when the checkout is not on the workspace's recorded branch, so
    /// branch cleanup must leave it alone.
    #[serde(default)]
    pub preserve_reason: Option<String>,
    pub linked: bool,
    pub bare: bool,
    pub registrations: Vec<PathBuf>,
    pub submodules: Vec<PathBuf>,
}

pub(crate) fn inspect_removal_repository(path: &Path) -> Result<RemovalRepository> {
    crate::paths::reject_redirect(&path.join(".git")).map_err(move_io)?;
    let bare = run(path, &["rev-parse".into(), "--is-bare-repository".into()])? == "true";
    let top = run(
        path,
        &[
            "rev-parse".into(),
            if bare {
                "--absolute-git-dir"
            } else {
                "--show-toplevel"
            }
            .into(),
        ],
    )?;
    if !same_path(&top, &git_path(path)) {
        return Err(move_io(std::io::Error::other(format!(
            "not a repository root: {}",
            path.display()
        ))));
    }
    let common = PathBuf::from(run(
        path,
        &[
            "rev-parse".into(),
            "--path-format=absolute".into(),
            "--git-common-dir".into(),
        ],
    )?);
    let admin = PathBuf::from(run(
        path,
        &["rev-parse".into(), "--absolute-git-dir".into()],
    )?);
    crate::paths::reject_redirect(&common).map_err(move_io)?;
    crate::paths::reject_redirect(&admin).map_err(move_io)?;
    let records = run(
        &common,
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )?;
    let record = records.split("\n\n").find(|record| {
        record.lines().any(|line| {
            line.strip_prefix("worktree ")
                .is_some_and(|value| same_path(value, &git_path(path)))
        })
    });
    if record.is_none() && (admin != common || !path.join(".git").is_file()) {
        return Err(move_io(std::io::Error::other(format!(
            "repository registration cannot be verified: {}",
            path.display()
        ))));
    }
    let branch = record
        .and_then(|record| {
            record
                .lines()
                .find_map(|line| line.strip_prefix("branch refs/heads/"))
        })
        .map(str::to_owned);
    Ok(RemovalRepository {
        path: path.into(),
        common,
        admin,
        branch,
        base_ref: None,
        preserve_reason: None,
        linked: is_linked_worktree(path),
        bare,
        registrations: records
            .lines()
            .filter_map(|line| line.strip_prefix("worktree ").map(PathBuf::from))
            .collect(),
        submodules: initialized_submodules(path)?
            .into_iter()
            .map(|(relative, _)| path.join(relative))
            .collect(),
    })
}

pub(crate) fn remove_verified_checkout(
    source: &Path,
    path: &Path,
    branch: Option<&str>,
) -> Result<()> {
    let records = run(
        source,
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )?;
    let record = records
        .split("\n\n")
        .find(|record| {
            record.lines().any(|line| {
                line.strip_prefix("worktree ")
                    .is_some_and(|value| same_path(value, &git_path(path)))
            })
        })
        .ok_or_else(|| {
            move_io(std::io::Error::other(format!(
                "missing registration: {}",
                path.display()
            )))
        })?;
    let actual = record
        .lines()
        .find_map(|line| line.strip_prefix("branch refs/heads/"));
    if actual != branch
        || record
            .lines()
            .any(|line| line == "locked" || line.starts_with("locked "))
    {
        return Err(move_io(std::io::Error::other(format!(
            "worktree registration changed or locked: {}",
            path.display()
        ))));
    }
    run(
        source,
        &[
            "worktree".into(),
            "remove".into(),
            "--force".into(),
            git_path(path),
        ],
    )?;
    Ok(())
}

pub(crate) fn missing_checkout_registration(
    source: &Path,
    path: &Path,
) -> Result<Option<StaleWorktree>> {
    match path.symlink_metadata() {
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(move_io(error)),
    }
    let list = run(
        source,
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )?;
    Ok(list
        .split("\n\n")
        .find(|record| {
            record.lines().any(|line| {
                line.strip_prefix("worktree ")
                    .is_some_and(|value| same_path(value, &git_path(path)))
            })
        })
        .map(|record| StaleWorktree {
            repository: source.to_string_lossy().into_owned(),
            path: path.into(),
            branch: record
                .lines()
                .find_map(|line| line.strip_prefix("branch refs/heads/"))
                .map(str::to_owned),
            base_ref: None,
        }))
}

pub fn preflight_remove_worktree(worktree: &Path, force: bool) -> Result<bool> {
    if !worktree.exists() {
        return Ok(false);
    }
    if !is_linked_worktree(worktree) {
        return Err(GitError::Command {
            command: "git rev-parse".into(),
            detail: format!("not a verified linked worktree: {}", worktree.display()),
        });
    }
    let common = run(worktree, &["rev-parse".into(), "--git-common-dir".into()])?;
    let list = run(
        Path::new(&common),
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )?;
    if list.split("\n\n").any(|record| {
        record.lines().any(|line| {
            line.strip_prefix("worktree ")
                .is_some_and(|path| same_path(path, &git_path(worktree)))
        }) && record
            .lines()
            .any(|line| line == "locked" || line.starts_with("locked "))
    }) {
        return Err(move_io(std::io::Error::other(format!(
            "worktree is locked; unlock it explicitly before removal: {}",
            worktree.display()
        ))));
    }
    let version = run(worktree, &["version".into()])?;
    let mut components = version.trim_start_matches("git version ").split('.');
    let major = components
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    let minor = components
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    if (major, minor) < (2, 30) {
        return Err(move_io(std::io::Error::other(
            "reversible worktree staging requires Git 2.30 or newer (git worktree repair)",
        )));
    }
    if run(
        worktree,
        &[
            "config".into(),
            "--get".into(),
            "extensions.worktreeConfig".into(),
        ],
    )
    .is_ok_and(|value| value == "true")
    {
        return Err(move_io(std::io::Error::other("per-worktree Git configuration cannot currently be staged safely; remove the worktree explicitly with Git after preserving its content")));
    }
    if !list.lines().any(|line| {
        line.strip_prefix("worktree ")
            .is_some_and(|value| same_path(value, &git_path(worktree)))
    }) {
        return Err(GitError::Command {
            command: "git worktree list".into(),
            detail: format!("worktree is not registered: {}", worktree.display()),
        });
    }
    if !force {
        if let Some(dirty) = dirty_worktree_paths(worktree)?.into_iter().next() {
            return Err(GitError::Dirty(dirty));
        }
    }
    WorktreeMove::prepare(worktree, worktree)?;
    Ok(true)
}
pub fn move_worktree(worktree: &Path, destination: &Path) -> Result<()> {
    let common = PathBuf::from(run(
        worktree,
        &["rev-parse".into(), "--git-common-dir".into()],
    )?);
    let root = common.parent().unwrap_or(Path::new("."));
    run(
        root,
        &[
            "worktree".into(),
            "move".into(),
            git_path(worktree),
            git_path(destination),
        ],
    )
    .map(|_| ())
}
pub fn remove_worktree(
    worktree: &Path,
    force: bool,
    delete_branch: bool,
) -> Result<(bool, Option<PendingBranchDeletion>)> {
    if !worktree.exists() {
        return Ok((false, None));
    }
    let branch = run(
        worktree,
        &[
            "symbolic-ref".into(),
            "--quiet".into(),
            "--short".into(),
            "HEAD".into(),
        ],
    )
    .ok();
    let common = PathBuf::from(run(
        worktree,
        &["rev-parse".into(), "--git-common-dir".into()],
    )?);
    let root = common.parent().unwrap_or(Path::new("."));
    let mut args = vec!["worktree".into(), "remove".into()];
    if force {
        args.push("--force".into());
    }
    args.push(git_path(worktree));
    run(root, &args)?;
    let pending = if delete_branch {
        branch
            .as_deref()
            .map(|branch| pending_deletion(root, branch))
            .transpose()?
            .flatten()
    } else {
        None
    };
    Ok((true, pending))
}

/// Finish removal from the verified source, even if a previous Git removal
/// deleted the checkout's .git marker before failing to delete other files.
pub fn remove_registered_worktree(
    source: &Path,
    worktree: &Path,
    branch: &str,
    delete_branch: bool,
) -> Result<Option<PendingBranchDeletion>> {
    if !has_worktree_registration(source, worktree)? {
        return Err(move_io(std::io::Error::other(format!(
            "worktree registration changed: {}",
            worktree.display()
        ))));
    }
    run(
        source,
        &[
            "worktree".into(),
            "remove".into(),
            "--force".into(),
            git_path(worktree),
        ],
    )?;
    if delete_branch {
        pending_deletion(source, branch)
    } else {
        Ok(None)
    }
}

/// Remove a worktree registration whose checkout directory is already gone.
/// Unlike `remove_worktree`, this never uses the worktree path itself as the
/// git command's working directory, so it works even when that directory no
/// longer exists on disk.
pub fn remove_stale_worktree(
    repository: &Path,
    worktree: &Path,
    branch: Option<&str>,
    delete_branch: bool,
) -> Result<Option<PendingBranchDeletion>> {
    match worktree.symlink_metadata() {
        Ok(_) => {
            return Err(move_io(std::io::Error::other(format!(
                "stale checkout path now contains content; preserving {}",
                worktree.display()
            ))));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(move_io(error)),
    }
    let listed = run(
        repository,
        &["worktree".into(), "list".into(), "--porcelain".into()],
    )?;
    if !listed.split("\n\n").any(|record| {
        record.lines().any(|line| {
            line.strip_prefix("worktree ")
                .is_some_and(|path| same_path(path, &git_path(worktree)))
        }) && record
            .lines()
            .find_map(|line| line.strip_prefix("branch refs/heads/"))
            == branch
    }) {
        return Err(move_io(std::io::Error::other(format!(
            "stale registration identity changed; preserving {}",
            worktree.display()
        ))));
    }
    run(
        repository,
        &[
            "worktree".into(),
            "remove".into(),
            "--force".into(),
            git_path(worktree),
        ],
    )?;
    if delete_branch {
        branch
            .map(|branch| pending_deletion(repository, branch))
            .transpose()
            .map(Option::flatten)
    } else {
        Ok(None)
    }
}
/// Count commits on `branch` that are not present on its configured
/// upstream. Returns `None` when `branch` has no upstream configured.
fn commits_ahead_of_upstream(repository: &Path, branch: &str) -> Option<u32> {
    let upstream = run(
        repository,
        &[
            "rev-parse".into(),
            "--abbrev-ref".into(),
            format!("{branch}@{{u}}"),
        ],
    )
    .ok()?;
    run(
        repository,
        &[
            "rev-list".into(),
            "--count".into(),
            format!("{upstream}..{branch}"),
        ],
    )
    .ok()?
    .trim()
    .parse::<u32>()
    .ok()
}
/// Delete `branch` if it is safe to do so automatically (it has a configured
/// upstream and no commits ahead of it); otherwise leave it alone.
fn delete_branch_if_safe(repository: &Path, branch: &str) -> Result<BranchDeletionOutcome> {
    Ok(match commits_ahead_of_upstream(repository, branch) {
        None => BranchDeletionOutcome::NoUpstream,
        Some(0) => {
            run(repository, &["branch".into(), "-d".into(), branch.into()])?;
            BranchDeletionOutcome::Deleted
        }
        Some(count) => BranchDeletionOutcome::Unpushed(count),
    })
}
/// Attempt an automatic safe deletion of `branch`, returning a
/// `PendingBranchDeletion` describing why it was left alone when it wasn't
/// safe to delete.
fn pending_deletion(repository: &Path, branch: &str) -> Result<Option<PendingBranchDeletion>> {
    Ok(match delete_branch_if_safe(repository, branch)? {
        BranchDeletionOutcome::Deleted => None,
        BranchDeletionOutcome::NoUpstream => Some(PendingBranchDeletion {
            repository: repository.to_path_buf(),
            branch: branch.to_owned(),
            unpushed_commits: None,
        }),
        BranchDeletionOutcome::Unpushed(count) => Some(PendingBranchDeletion {
            repository: repository.to_path_buf(),
            branch: branch.to_owned(),
            unpushed_commits: Some(count),
        }),
    })
}

pub fn cleanup_removed_worktree_branch(
    repository: &Path,
    branch: &str,
) -> Result<Option<PendingBranchDeletion>> {
    if branch_tip(repository, branch).is_none() {
        return Ok(None);
    }
    pending_deletion(repository, branch)
}

fn merged_into(repository: &Path, branch: &str, base_ref: &str) -> Result<bool> {
    let branch_ref = if branch.starts_with("refs/") {
        branch.to_owned()
    } else {
        format!("refs/heads/{branch}")
    };
    let count = run(
        repository,
        &[
            "rev-list".into(),
            "--count".into(),
            format!("{base_ref}..{branch_ref}"),
        ],
    )?;
    if count.trim() == "0" {
        return Ok(true);
    }

    let merge_base = run(
        repository,
        &["merge-base".into(), base_ref.into(), branch_ref.clone()],
    )?;
    let tree = |reference: &str| {
        run(
            repository,
            &["rev-parse".into(), format!("{reference}^{{tree}}")],
        )
    };
    // Empty net changes alone do not prove that divergent commits were integrated.
    if tree(&branch_ref)? == tree(&merge_base)? {
        return Ok(false);
    }
    let base_tree = tree(base_ref)?;
    let objects = run(
        repository,
        &[
            "rev-parse".into(),
            "--path-format=absolute".into(),
            "--git-path".into(),
            "objects".into(),
        ],
    )?;
    let temporary = tempfile::tempdir().map_err(|error| GitError::Command {
        command: "git merge-tree".into(),
        detail: error.to_string(),
    })?;
    let mut command = git_command(repository);
    // Custom drivers can discard changes or mutate files; never use them as proof.
    let configuration = run(
        repository,
        &["config".into(), "--null".into(), "--list".into()],
    )?;
    for record in configuration.split('\0') {
        if let Some((key, _)) = record.split_once('\n') {
            if key.starts_with("merge.") && key.ends_with(".driver") {
                command.args(["-c", &format!("{key}=false")]);
            }
        }
    }
    // Quarantine merge objects so previews never write to the repository.
    let output = command
        .args(["merge-tree", "--write-tree", base_ref, &branch_ref])
        .env("GIT_OBJECT_DIRECTORY", temporary.path())
        .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects)
        .output()
        .map_err(|error| GitError::Command {
            command: "git merge-tree --write-tree".into(),
            detail: error.to_string(),
        })?;
    if output.status.code() == Some(1) {
        return Ok(false);
    }
    if !output.status.success() {
        return Err(GitError::Command {
            command: "git merge-tree --write-tree".into(),
            detail: String::from_utf8_lossy(&output.stderr).trim().into(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim() == base_tree)
}

fn tracked_remote(repository: &Path, branch: &str) -> Result<Option<(String, String)>> {
    let value = run(
        repository,
        &[
            "for-each-ref".into(),
            "--format=%(upstream:remotename)%00%(upstream:remoteref)".into(),
            format!("refs/heads/{branch}"),
        ],
    )?;
    let Some((remote, reference)) = value.split_once('\0') else {
        return Ok(None);
    };
    let Some(remote_branch) = reference.strip_prefix("refs/heads/") else {
        return Ok(None);
    };
    if remote.is_empty() || remote_branch.is_empty() {
        return Ok(None);
    }
    Ok(Some((remote.to_owned(), remote_branch.to_owned())))
}

fn preserved(reason: impl Into<String>) -> BranchActionOutcome {
    BranchActionOutcome {
        status: "preserved",
        reason: Some(reason.into()),
    }
}

fn failed(error: impl ToString) -> BranchActionOutcome {
    BranchActionOutcome {
        status: "failed",
        reason: Some(error.to_string()),
    }
}

/// Report a workspace branch that cleanup deliberately leaves untouched.
pub fn preserved_workspace_branch(
    repository: &Path,
    branch: &str,
    base_ref: Option<&str>,
    delete_local: bool,
    delete_remote: bool,
    reason: &str,
) -> BranchCleanupOutcome {
    let action = |requested: bool| {
        if requested {
            preserved(reason)
        } else {
            BranchActionOutcome {
                status: "not_requested",
                reason: None,
            }
        }
    };
    BranchCleanupOutcome {
        repository: repository.to_path_buf(),
        branch: branch.to_owned(),
        base_ref: base_ref.map(str::to_owned),
        local: action(delete_local),
        remote: action(delete_remote),
    }
}

pub fn preview_workspace_branch(
    repository: &Path,
    branch: &str,
    base_ref: Option<&str>,
    delete_local: bool,
    delete_remote: bool,
) -> BranchCleanupOutcome {
    let mut outcome = BranchCleanupOutcome {
        repository: repository.to_path_buf(),
        branch: branch.to_owned(),
        base_ref: base_ref.map(str::to_owned),
        local: BranchActionOutcome {
            status: if delete_local {
                "pending"
            } else {
                "not_requested"
            },
            reason: None,
        },
        remote: BranchActionOutcome {
            status: if delete_remote {
                "pending"
            } else {
                "not_requested"
            },
            reason: None,
        },
    };
    if branch_tip(repository, branch).is_none() {
        if delete_local {
            outcome.local.status = "not_found";
        }
        if delete_remote {
            outcome.remote =
                preserved("local branch is missing; tracked remote cannot be verified");
        }
        return outcome;
    }
    let Some(base_ref) = base_ref else {
        if delete_local {
            outcome.local = preserved("configured base ref is unknown");
        }
        if delete_remote {
            outcome.remote = preserved("configured base ref is unknown");
        }
        return outcome;
    };
    match merged_into(repository, branch, base_ref) {
        Ok(true) => {
            if delete_local {
                outcome.local.status = "would_delete";
            }
            if delete_remote {
                outcome.remote = match tracked_remote(repository, branch) {
                    Ok(Some(_)) => BranchActionOutcome {
                        status: "requires_revalidation",
                        reason: Some(
                            "remote tip will be fetched and merge-checked during execution".into(),
                        ),
                    },
                    Ok(None) => preserved("branch has no tracked remote branch"),
                    Err(error) => failed(error),
                };
            }
        }
        Ok(false) => {
            let reason = format!("branch is not merged into {base_ref}");
            if delete_local {
                outcome.local = preserved(reason.clone());
            }
            if delete_remote {
                outcome.remote = preserved(reason);
            }
        }
        Err(error) => {
            if delete_local {
                outcome.local = failed(&error);
            }
            if delete_remote {
                outcome.remote = failed(error);
            }
        }
    }
    outcome
}

pub fn cleanup_workspace_branch(
    repository: &Path,
    branch: &str,
    base_ref: Option<&str>,
    delete_local: bool,
    delete_remote: bool,
) -> BranchCleanupOutcome {
    let mut outcome = BranchCleanupOutcome {
        repository: repository.to_path_buf(),
        branch: branch.to_owned(),
        base_ref: base_ref.map(str::to_owned),
        local: BranchActionOutcome {
            status: if delete_local {
                "pending"
            } else {
                "not_requested"
            },
            reason: None,
        },
        remote: BranchActionOutcome {
            status: if delete_remote {
                "pending"
            } else {
                "not_requested"
            },
            reason: None,
        },
    };
    let Some(expected_tip) = branch_tip(repository, branch) else {
        if delete_local {
            outcome.local.status = "not_found";
        }
        if delete_remote {
            outcome.remote =
                preserved("local branch is missing; tracked remote cannot be verified");
        }
        return outcome;
    };
    let tracked = if delete_remote {
        match tracked_remote(repository, branch) {
            Ok(value) => value,
            Err(error) => {
                outcome.remote = failed(error);
                None
            }
        }
    } else {
        None
    };
    let Some(base_ref) = base_ref else {
        let reason = "configured base ref is unknown";
        if delete_local {
            outcome.local = preserved(reason);
        }
        if delete_remote && outcome.remote.status == "pending" {
            outcome.remote = preserved(reason);
        }
        return outcome;
    };
    match merged_into(repository, branch, base_ref) {
        Ok(true) => {}
        Ok(false) => {
            let reason = format!("branch is not merged into {base_ref}");
            if delete_local {
                outcome.local = preserved(reason.clone());
            }
            if delete_remote && outcome.remote.status == "pending" {
                outcome.remote = preserved(reason);
            }
            return outcome;
        }
        Err(error) => {
            if delete_local {
                outcome.local = failed(&error);
            }
            if delete_remote && outcome.remote.status == "pending" {
                outcome.remote = failed(error);
            }
            return outcome;
        }
    }
    if delete_remote && outcome.remote.status == "pending" {
        outcome.remote = match tracked {
            None => preserved("branch has no tracked remote branch"),
            Some((remote, remote_branch)) => {
                let result: Result<BranchActionOutcome> = (|| {
                    run(
                        repository,
                        &["fetch".into(), "--prune".into(), remote.clone()],
                    )?;
                    let remote_ref = format!("refs/remotes/{remote}/{remote_branch}");
                    if !ref_exists(repository, &remote_ref) {
                        return Ok(BranchActionOutcome {
                            status: "not_found",
                            reason: None,
                        });
                    }
                    if !merged_into(repository, &remote_ref, base_ref)? {
                        return Ok(preserved(format!(
                            "remote branch is not merged into {base_ref}"
                        )));
                    }
                    run(
                        repository,
                        &["push".into(), remote, "--delete".into(), remote_branch],
                    )?;
                    Ok(BranchActionOutcome {
                        status: "deleted",
                        reason: None,
                    })
                })();
                result.unwrap_or_else(failed)
            }
        };
    }
    if delete_local {
        outcome.local = match merged_into(repository, branch, base_ref) {
            Ok(true) => match run(
                repository,
                &[
                    "update-ref".into(),
                    "-d".into(),
                    format!("refs/heads/{branch}"),
                    expected_tip,
                ],
            ) {
                Ok(_) => BranchActionOutcome {
                    status: "deleted",
                    reason: None,
                },
                Err(error) => failed(error),
            },
            Ok(false) => preserved(format!(
                "branch is no longer merged into {base_ref}; it changed during removal"
            )),
            Err(error) => failed(error),
        };
    }
    outcome
}
/// Forcibly delete `branch` in `repository`, bypassing the "merged into
/// upstream" safety check that `git branch -d` performs.
pub fn force_delete_branch(repository: &Path, branch: &str) -> Result<()> {
    run(repository, &["branch".into(), "-D".into(), branch.into()]).map(|_| ())
}
pub fn prune_worktrees(repository: &Path) -> Result<()> {
    run(repository, &["worktree".into(), "prune".into()]).map(|_| ())
}
