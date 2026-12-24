//! Transactional workspace lifecycle orchestration.

use crate::{
    gitops, helpers,
    model::{HelperMode, RepositoryIdentity, RepositoryRole, WorkspaceMetadata, WorkspacePurpose},
    paths, store,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

#[path = "removal.rs"]
mod full_removal;

#[derive(Debug, Error)]
pub enum WorkspaceError {
    #[error("workspace name is invalid")]
    InvalidName,
    #[error("invalid argument: {0}")]
    InvalidInput(String),
    #[error("workspace not found: {0}")]
    NotFound(String),
    #[error("workspace already contains unmanaged content: {0}")]
    Unmanaged(String),
    #[error("workspace removal blocked at {path}: {reason}. {remediation}")]
    RemovalBlocked {
        path: PathBuf,
        reason: String,
        remediation: String,
    },
    #[error("workspace removal selection changed at {path}: {reason}; rerun removal")]
    RemovalChanged { path: PathBuf, reason: String },
    #[error("workspace cleanup incomplete: {0}")]
    PartialCleanup(String),
    #[error("workspace settings cleanup incomplete: {0}")]
    SettingsCleanup(#[source] crate::integrations::IntegrationError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Git(#[from] gitops::GitError),
    #[error(transparent)]
    Neovim(#[from] crate::neovim::NeovimError),
    #[error(transparent)]
    Session(#[from] crate::session::SessionError),
}

#[derive(Debug, Clone, Default)]
pub struct CreateOptions {
    pub purpose: Option<WorkspacePurpose>,
    pub active_repos: Vec<PathBuf>,
    pub no_active_repos: bool,
    pub allow_empty_active_repos: bool,
    pub helper_repos: Vec<PathBuf>,
    pub fetch: bool,
    pub agents_file: bool,
    pub description: Option<String>,
    pub prune_helpers: bool,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub helper_mode: HelperMode,
    pub work_item: Option<String>,
    pub shell: Option<String>,
    pub launch_command: Option<String>,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub agency: bool,
    pub yolo: bool,
    pub persist_agent_session: bool,
    pub agent_session_id: Option<String>,
    pub agent_session_name: Option<String>,
    pub resume_command_template: Option<String>,
    pub start_command_template: Option<String>,
    pub neovim: bool,
    pub neovim_layout_script: Option<String>,
    pub vscode_profile: bool,
    pub icon: Option<String>,
    pub tab_color: Option<String>,
    pub allow_app_title: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateOptions {
    pub add_active_repos: Vec<PathBuf>,
    pub remove_active_repos: Vec<String>,
    pub add_helper_repos: Vec<PathBuf>,
    pub remove_helper_repos: Vec<String>,
    pub fetch: bool,
    pub agents_file: bool,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub helper_mode: Option<HelperMode>,
    pub work_item: Option<String>,
    pub description: Option<String>,
    pub shell: Option<String>,
    pub launch_command: Option<String>,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub agency: Option<bool>,
    pub yolo: Option<bool>,
    pub persist_agent_session: Option<bool>,
    pub agent_session_id: Option<String>,
    pub agent_session_name: Option<String>,
    pub resume_command_template: Option<String>,
    pub start_command_template: Option<String>,
    pub neovim: Option<bool>,
    pub neovim_layout_script: Option<String>,
    pub force: bool,
    pub dry_run: bool,
    pub delete_branch: bool,
    pub icon: Option<String>,
    pub tab_color: Option<String>,
    pub allow_app_title: Option<bool>,
}

/// Result of [`WorkspaceService::remove`]. `pending_branch_deletions`
/// contains any branches that were requested for deletion but left alone
/// because deleting them automatically was not judged safe (no upstream, or
/// commits not yet pushed to it).
#[derive(Debug, Clone, Default)]
pub struct RemoveOutcome {
    pub removed: bool,
    pub pending_branch_deletions: Vec<gitops::PendingBranchDeletion>,
    pub branch_outcomes: Vec<gitops::BranchCleanupOutcome>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RemovalRepositorySummary {
    pub path: PathBuf,
    pub kind: &'static str,
    pub source: Option<PathBuf>,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub dirty: bool,
    #[serde(skip)]
    pub preserve_reason: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RemovalSummary {
    pub workspace: PathBuf,
    pub present: bool,
    pub repositories: Vec<RemovalRepositorySummary>,
    pub dirty_worktrees: Vec<PathBuf>,
    pub user_content: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

/// Read-only directory removal selection. Normal execution reuses this initial
/// inventory and dirty status; boundaries and recovery state are still checked.
pub struct RemovalInventory {
    pub dirty_worktrees: Vec<PathBuf>,
    pub user_content: Vec<PathBuf>,
    pub workspace: PathBuf,
    name: String,
    metadata: Option<WorkspaceMetadata>,
    metadata_bytes: Option<Vec<u8>>,
    targets: Vec<PathBuf>,
    recovery: Option<LifecycleJournal>,
    recovery_bytes: Option<Vec<u8>>,
    orphaned: Vec<gitops::StaleWorktree>,
    full: Option<full_removal::Inventory>,
}

impl RemovalInventory {
    pub fn summary(&self) -> RemovalSummary {
        full_removal::summary(self)
    }
}

pub struct WorkspaceService {
    pub code_root: PathBuf,
    pub work_root: PathBuf,
    progress: crate::progress::Progress,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct LifecycleJournal {
    #[serde(skip)]
    progress: crate::progress::Progress,
    workspace: PathBuf,
    staging: PathBuf,
    remove_workspace_if_empty: bool,
    moved: Vec<(PathBuf, PathBuf)>,
    moved_worktrees: Vec<gitops::WorktreeMove>,
    created_worktrees: Vec<PathBuf>,
    created_branches: Vec<(PathBuf, String, String)>,
    stale_worktrees: Vec<(PathBuf, PathBuf, String)>,
    created_helpers: Vec<PathBuf>,
    generated: Vec<(PathBuf, Option<Vec<u8>>)>,
    #[serde(default)]
    removal_metadata: Option<WorkspaceMetadata>,
    #[serde(default)]
    removal_committing: bool,
    #[serde(default)]
    removal_delete_branch: bool,
    #[serde(default)]
    removal_delete_remote_branch: bool,
    #[serde(default)]
    removal_owned_workspace: bool,
    #[serde(default)]
    removal_metadata_present: bool,
    #[serde(default)]
    removal_started_worktrees: Vec<PathBuf>,
    #[serde(default)]
    removal_scope: Option<full_removal::Scope>,
}

impl LifecycleJournal {
    fn new(workspace: &Path, suffix: &str) -> Self {
        Self {
            progress: crate::progress::Progress::default(),
            workspace: workspace.to_path_buf(),
            staging: workspace
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(format!(
                    ".{}.{}.{}.{}",
                    workspace.file_name().unwrap().to_string_lossy(),
                    suffix,
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                )),
            remove_workspace_if_empty: false,
            moved: Vec::new(),
            moved_worktrees: Vec::new(),
            created_worktrees: Vec::new(),
            created_branches: Vec::new(),
            stale_worktrees: Vec::new(),
            created_helpers: Vec::new(),
            generated: Vec::new(),
            removal_metadata: None,
            removal_committing: false,
            removal_delete_branch: false,
            removal_delete_remote_branch: false,
            removal_owned_workspace: false,
            removal_metadata_present: false,
            removal_started_worktrees: Vec::new(),
            removal_scope: None,
        }
    }

    fn record_recovery(&self) -> io::Result<()> {
        fs::create_dir_all(&self.staging)?;
        crate::persistence::atomic_write(
            &self.staging.join("recovery.json"),
            &serde_json::to_vec_pretty(self)?,
        )?;
        Ok(())
    }

    fn add_worktree(
        &mut self,
        source: &Path,
        destination: &Path,
        branch: &str,
        base_ref: Option<&str>,
        fetch: bool,
    ) -> Result<(), WorkspaceError> {
        self.created_worktrees.push(destination.to_path_buf());
        self.record_recovery()?;
        if let Some(tip) = gitops::prepare_worktree_branch_with_progress(
            source,
            branch,
            base_ref,
            fetch,
            &self.progress,
        )? {
            self.created_branches
                .push((source.to_path_buf(), branch.into(), tip));
        }
        self.record_recovery()?;
        let _phase = self
            .progress
            .phase(format!("Creating worktree {}", destination.display()));
        gitops::add_worktree(source, destination, branch, None, false).map_err(Into::into)
    }

    fn snapshot(&mut self, path: &Path) -> io::Result<()> {
        if !self.generated.iter().any(|(saved, _)| saved == path) {
            let original = match path.symlink_metadata() {
                Ok(_) => Some(fs::read(path)?),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            self.generated.push((path.to_path_buf(), original));
        }
        self.record_recovery()?;
        Ok(())
    }

    fn stage_path(&mut self, path: &Path, label: &str) -> io::Result<()> {
        match path.symlink_metadata() {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let staged = self.staging.join(label).join(path.file_name().unwrap());
        fs::create_dir_all(staged.parent().unwrap())?;
        self.moved.push((staged.clone(), path.to_path_buf()));
        self.record_recovery()?;
        fs::rename(path, &staged)?;
        Ok(())
    }

    fn stage_worktree(&mut self, path: &Path, label: &str) -> Result<(), WorkspaceError> {
        let _phase = self
            .progress
            .phase(format!("Staging worktree {} for recovery", path.display()));
        if !path.exists() {
            return Ok(());
        }
        let staged = self.staging.join(label).join(path.file_name().unwrap());
        fs::create_dir_all(staged.parent().unwrap())?;
        let plan = gitops::WorktreeMove::prepare(path, &staged)?;
        self.moved_worktrees.push(plan);
        self.record_recovery()?;
        self.moved_worktrees.last().unwrap().execute()?;
        Ok(())
    }

    fn rollback(&mut self) -> io::Result<()> {
        let _phase = self
            .progress
            .phase("Rolling back incomplete workspace changes");
        let mut failures = Vec::new();
        for path in self.created_helpers.iter().rev() {
            if let Err(error) = helpers::remove_path_with_progress(path, &self.progress) {
                failures.push(error.to_string());
            }
        }
        for path in self.created_worktrees.iter().rev() {
            let _phase = self
                .progress
                .phase(format!("Removing incomplete worktree {}", path.display()));
            if let Err(error) = gitops::remove_worktree(path, true, false) {
                failures.push(error.to_string());
            }
        }
        for (source, branch, tip) in self.created_branches.iter().rev() {
            if let Err(error) = gitops::rollback_branch(source, branch, tip) {
                failures.push(error.to_string());
            }
        }
        for (path, original) in self.generated.iter().rev() {
            match original {
                Some(bytes) => {
                    if fs::read(path).ok().as_ref() != Some(bytes) {
                        if let Err(error) = crate::persistence::atomic_write(path, bytes) {
                            failures.push(error.to_string());
                        }
                    }
                }
                None => {
                    if let Err(error) = fs::remove_file(path) {
                        if error.kind() != io::ErrorKind::NotFound {
                            failures.push(error.to_string());
                        }
                    }
                }
            }
        }
        for plan in self.moved_worktrees.iter().rev() {
            if let Err(error) = plan.restore() {
                failures.push(error.to_string());
            }
        }
        for (staged, original) in self.moved.iter().rev() {
            if staged.symlink_metadata().is_ok() {
                let restored = fs::create_dir_all(original.parent().unwrap()).and_then(|_| {
                    if original.symlink_metadata().is_ok() {
                        return Err(io::Error::other(format!(
                            "restore destination exists: {}",
                            original.display()
                        )));
                    }
                    fs::rename(staged, original)
                });
                if let Err(error) = restored {
                    failures.push(error.to_string());
                }
            }
        }
        if !failures.is_empty() {
            return Err(io::Error::other(format!(
                "rollback incomplete; recovery retained at {}: {}",
                self.staging.display(),
                failures.join("; ")
            )));
        }
        helpers::remove_path_with_progress(&self.staging, &self.progress)?;
        if self.remove_workspace_if_empty {
            remove_managed_empty_directories(&self.workspace)?;
            helpers::remove_empty_directory(&self.workspace)?;
        }
        Ok(())
    }

    /// `delete_branch` names the workspace branch to delete; a staged worktree
    /// that has been switched to another branch (or detached) keeps its branch.
    fn commit(self, delete_branch: Option<&str>) -> io::Result<Vec<gitops::PendingBranchDeletion>> {
        let _phase = self.progress.phase("Finalizing workspace changes");
        let mut pending = Vec::new();
        for plan in &self.moved_worktrees {
            let _phase = self.progress.phase(format!(
                "Removing staged worktree {}",
                plan.staged.display()
            ));
            let delete = delete_branch.is_some_and(|branch| {
                gitops::current_branch(&plan.staged).is_some_and(|current| current == branch)
            });
            let (_, branch_pending) =
                gitops::remove_worktree(&plan.staged, true, delete).map_err(|error| {
                    io::Error::other(format!(
                        "partial cleanup; recovery retained at {}: {error}",
                        self.staging.display()
                    ))
                })?;
            pending.extend(branch_pending);
        }
        for (source, path, branch) in &self.stale_worktrees {
            pending.extend(
                gitops::remove_stale_worktree(source, path, Some(branch), delete_branch.is_some())
                    .map_err(|error| {
                        io::Error::other(format!(
                            "partial cleanup; recovery retained at {}: {error}",
                            self.staging.display()
                        ))
                    })?,
            );
        }
        if self.staging.exists() {
            let deleting = self.progress.entries(format!(
                "Deleting files staged from {}",
                self.workspace.display()
            ));
            for entry in fs::read_dir(&self.staging)? {
                let entry = entry?;
                if entry.file_name() != "recovery.json" {
                    helpers::remove_path_counted(&entry.path(), &deleting).map_err(|error| {
                        io::Error::other(format!(
                            "partial cleanup; recovery retained at {}: {error}",
                            self.staging.display()
                        ))
                    })?;
                }
            }
            fs::remove_file(self.staging.join("recovery.json"))?;
            fs::remove_dir(&self.staging)?;
        }
        Ok(pending)
    }
}

impl WorkspaceService {
    pub fn new(code_root: impl Into<PathBuf>, work_root: impl Into<PathBuf>) -> Self {
        let code_root = code_root.into();
        let work_root = work_root.into();
        Self {
            code_root: paths::identity(&code_root).unwrap_or(code_root),
            work_root: paths::identity(&work_root).unwrap_or(work_root),
            progress: crate::progress::Progress::default(),
        }
    }
    pub fn with_progress(mut self, progress: crate::progress::Progress) -> Self {
        self.progress = progress;
        self
    }
    pub fn workspace_path(&self, name: &str) -> Result<PathBuf, WorkspaceError> {
        paths::workspace_path(name, &self.work_root).map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidInput {
                WorkspaceError::InvalidName
            } else {
                e.into()
            }
        })
    }

    pub fn new_workspace(
        &self,
        name: &str,
        mut options: CreateOptions,
    ) -> Result<WorkspaceMetadata, WorkspaceError> {
        let _phase = self.progress.phase(format!("Creating workspace {name}"));
        let validating = self.progress.phase("Validating repositories and workspace");
        let workspace = self.workspace_path(name)?;
        let _lock = crate::locking::acquire(&workspace)?;
        fs::create_dir_all(&self.work_root)?;
        validate_boundaries(&workspace)?;
        reject_pending_removal(&workspace)?;
        let existing = match store::metadata_path(&workspace).symlink_metadata() {
            Ok(_) => {
                let mut metadata = self.read_for_update(&workspace, name)?;
                validate_recorded(&workspace, &mut metadata)?;
                Some(metadata)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        if existing.is_none() {
            reject_unrecorded_candidates(&workspace, None)?;
        }
        let mut active_identities = resolve_repositories(
            &options.active_repos,
            &workspace,
            RepositoryRole::Active,
            options.helper_mode,
        )?;
        let helper_identities = resolve_repositories(
            &options.helper_repos,
            &workspace,
            RepositoryRole::Helper,
            options.helper_mode,
        )?;
        preflight_add(existing.as_ref(), &active_identities)?;
        preflight_add(existing.as_ref(), &helper_identities)?;
        options.active_repos = active_identities
            .iter()
            .map(|item| PathBuf::from(&item.source))
            .collect();
        options.helper_repos = helper_identities
            .iter()
            .map(|item| PathBuf::from(&item.source))
            .collect();
        if let Some(metadata) = &existing {
            let retained = metadata.helper_repos.iter().any(|name| {
                !options.prune_helpers || helper_identities.iter().any(|item| item.name == *name)
            });
            if metadata.helper_mode != options.helper_mode && retained {
                return Err(WorkspaceError::InvalidInput("helper mode cannot change while helpers are retained; remove helpers first, then re-add with the desired mode".into()));
            }
            if options
                .branch
                .as_ref()
                .is_some_and(|branch| branch != &metadata.branch)
                && !metadata.active_repos.is_empty()
            {
                return Err(WorkspaceError::InvalidInput(
                    "cannot change the branch of retained worktrees".into(),
                ));
            }
        }
        let branch = options.branch.unwrap_or_else(|| {
            existing
                .as_ref()
                .map(|m| m.branch.clone())
                .unwrap_or_else(|| name.to_owned())
        });
        if options.no_active_repos
            && (!options.active_repos.is_empty()
                || existing
                    .as_ref()
                    .is_some_and(|metadata| !metadata.active_repos.is_empty()))
        {
            return Err(WorkspaceError::InvalidInput(
                "--no-active-repos cannot be combined with requested or existing active repositories; use update to remove existing repositories".into(),
            ));
        }
        if options.active_repos.is_empty()
            && existing.is_none()
            && !options.no_active_repos
            && !options.allow_empty_active_repos
        {
            return Err(WorkspaceError::InvalidInput(
                "at least one active repository is required; use --no-active-repos to create without one".into(),
            ));
        }
        if repository_paths_overlap(&options.active_repos, &options.helper_repos) {
            return Err(WorkspaceError::InvalidInput(
                "a repository cannot be both active and helper".into(),
            ));
        }
        let template_explicit =
            options.resume_command_template.is_some() || options.start_command_template.is_some();
        if options.agent.is_some() && template_explicit {
            return Err(WorkspaceError::InvalidInput(
                "--agent cannot be combined with command templates".into(),
            ));
        }
        if !options.persist_agent_session
            && (options.agent_session_id.is_some()
                || options.agent_session_name.is_some()
                || template_explicit)
        {
            return Err(WorkspaceError::InvalidInput(
                "session identity and template parameters require --persist-agent-session".into(),
            ));
        }
        if options.model.as_deref().is_some_and(str::is_empty) {
            return Err(WorkspaceError::InvalidInput(
                "--model must be non-empty".into(),
            ));
        }
        if options.neovim
            && !options.persist_agent_session
            && options.launch_command.is_none()
            && options.agent.is_none()
            && !template_explicit
            && options.neovim_layout_script.is_none()
        {
            return Err(WorkspaceError::InvalidInput(
                "--neovim requires an agent, launch command, persistent session, or layout script"
                    .into(),
            ));
        }
        let session_id = options.agent_session_id.clone().or_else(|| {
            options
                .persist_agent_session
                .then(crate::session::new_session_id)
        });
        let session_name = options.agent_session_name.clone().or_else(|| {
            options
                .persist_agent_session
                .then(|| format!("LOCI: {name}"))
        });
        let default_launch = (options.persist_agent_session || options.model.is_some())
            && options.launch_command.is_none()
            && options.agent.is_none()
            && !template_explicit;
        crate::session::compute_effective_launch_command(
            &crate::session::EffectiveLaunchCommandRequest {
                launch_command: if default_launch {
                    "copilot".into()
                } else {
                    options.launch_command.clone().unwrap_or_default()
                },
                model: options.model.clone(),
                persist_agent_session: options.persist_agent_session,
                agent_session_id: session_id.clone().unwrap_or_default(),
                agent_session_name: session_name.clone().unwrap_or_default(),
                workspace_name: name.into(),
                workspace_path: workspace.to_string_lossy().into_owned(),
                resume_command_template: options
                    .resume_command_template
                    .clone()
                    .unwrap_or_default(),
                start_command_template: options.start_command_template.clone().unwrap_or_default(),
                agent: options.agent.clone().unwrap_or_default(),
                agency: options.agency,
                yolo: options.yolo,
            },
        )?;

        let workspace_existed = workspace.exists();
        fs::create_dir_all(&workspace)?;
        drop(validating);
        let mut journal = LifecycleJournal::new(&workspace, "creating");
        journal.progress = self.progress.clone();
        journal.remove_workspace_if_empty = !workspace_existed;
        let result = (|| {
            for identity in &mut active_identities {
                let source = Path::new(&identity.source);
                let destination = Path::new(&identity.destination);
                if destination.exists() {
                    if !gitops::is_expected_worktree(source, destination, &branch) {
                        return Err(WorkspaceError::Unmanaged(destination.display().to_string()));
                    }
                } else {
                    journal.add_worktree(
                        source,
                        destination,
                        &branch,
                        options.base_ref.as_deref(),
                        options.fetch,
                    )?;
                }
                identity.base_ref = gitops::configured_base_ref(
                    source,
                    options.base_ref.as_deref(),
                    options.fetch,
                )?;
            }
            for identity in &helper_identities {
                let source = Path::new(&identity.source);
                let destination = Path::new(&identity.destination);
                if !destination.exists() {
                    journal.created_helpers.push(destination.into());
                    journal.record_recovery()?;
                    helpers::add_helper_with_progress(
                        &workspace.join("helpers"),
                        source,
                        options.helper_mode,
                        &self.progress,
                    )
                    .map_err(|error| path_error("add helper from", source, error))?;
                }
            }
            let mut prune_warnings = Vec::new();
            if options.prune_helpers {
                let wanted = options
                    .helper_repos
                    .iter()
                    .filter_map(|path| path.file_name())
                    .map(|name| name.to_string_lossy().to_ascii_lowercase())
                    .collect::<std::collections::HashSet<_>>();
                if let Some(existing) = existing.as_ref() {
                    let mut owned = existing.clone();
                    for name in &existing.helper_repos {
                        if !wanted.contains(&name.to_ascii_lowercase()) {
                            stage_repository(
                                &mut journal,
                                &mut owned,
                                name,
                                RepositoryRole::Helper,
                            )?;
                        }
                    }
                    prune_warnings = owned.warnings;
                }
            }
            let active = existing
                .as_ref()
                .map(|m| m.active_repos.clone())
                .unwrap_or_default();
            let mut helper = existing
                .as_ref()
                .map(|m| m.helper_repos.clone())
                .unwrap_or_default();
            if options.prune_helpers {
                helper.clear();
            }
            for source in options.helper_repos {
                let n = source.file_name().unwrap().to_string_lossy().to_string();
                if !helper.iter().any(|v| v.eq_ignore_ascii_case(&n)) {
                    helper.push(n);
                }
            }
            let registry = crate::agents::AgentRegistry::load()
                .map_err(|e| WorkspaceError::InvalidInput(e.to_string()))?;
            let base_request = crate::session::EffectiveLaunchCommandRequest {
                launch_command: if default_launch {
                    "copilot".into()
                } else {
                    options.launch_command.clone().unwrap_or_default()
                },
                model: options.model.clone(),
                persist_agent_session: false,
                agent_session_id: String::new(),
                agent_session_name: String::new(),
                workspace_name: name.into(),
                workspace_path: workspace.to_string_lossy().into(),
                resume_command_template: options
                    .resume_command_template
                    .clone()
                    .unwrap_or_default(),
                start_command_template: options.start_command_template.clone().unwrap_or_default(),
                agent: options.agent.clone().unwrap_or_default(),
                agency: options.agency,
                yolo: options.yolo,
            };
            let base_launch = crate::session::compute_effective_launch_command_with_registry(
                &base_request,
                &registry,
            )?;
            let effective_request = crate::session::EffectiveLaunchCommandRequest {
                persist_agent_session: options.persist_agent_session,
                agent_session_id: session_id.clone().unwrap_or_default(),
                agent_session_name: session_name.clone().unwrap_or_default(),
                ..base_request.clone()
            };
            let effective = crate::session::compute_effective_launch_command_with_registry(
                &effective_request,
                &registry,
            )?;
            let mut ownership = existing.clone().unwrap_or_default();
            ownership.warnings.extend(prune_warnings);
            let effective =
                if options.neovim && prepare_neovim(&workspace, &mut ownership, &mut journal)? {
                    let custom = options.neovim_layout_script.as_deref().map(Path::new);
                    let _layout = self.progress.phase("Updating generated Neovim layout");
                    let command = crate::neovim::write_layout(&workspace, &effective, custom)?;
                    record_neovim(&workspace, &mut ownership)?;
                    Some(command)
                } else if options.neovim {
                    existing
                        .as_ref()
                        .and_then(|metadata| metadata.effective_launch_command.clone())
                } else if effective.is_empty() {
                    None
                } else {
                    Some(effective)
                };
            let mut metadata = WorkspaceMetadata {
                schema_version: existing
                    .as_ref()
                    .map_or(crate::model::CURRENT_SCHEMA_VERSION, |m| m.schema_version),
                min_reader_version: existing.as_ref().and_then(|m| m.min_reader_version),
                name: name.into(),
                path: workspace.to_string_lossy().into(),
                branch,
                purpose: options
                    .purpose
                    .or_else(|| existing.as_ref().and_then(|metadata| metadata.purpose)),
                active_repos: active,
                helper_repos: helper,
                helper_mode: options.helper_mode,
                repositories: ownership.repositories,
                generated_files: ownership.generated_files,
                warnings: ownership.warnings,
                work_item: options.work_item,
                shell: options.shell,
                launch_command: (!base_launch.is_empty()).then_some(base_launch),
                model: options.model,
                effective_launch_command: effective,
                agent: options.agent,
                agency: options.agency,
                yolo: options.yolo,
                persist_agent_session: options.persist_agent_session,
                agent_session_id: session_id,
                agent_session_name: session_name,
                resume_command_template: options.resume_command_template,
                start_command_template: options.start_command_template,
                neovim: options.neovim,
                neovim_layout_script: options.neovim_layout_script,
                vscode_profile: options.vscode_profile,
                icon: options
                    .icon
                    .or_else(|| existing.as_ref().and_then(|m| m.icon.clone())),
                tab_color: options
                    .tab_color
                    .or_else(|| existing.as_ref().and_then(|m| m.tab_color.clone())),
                allow_app_title: options
                    .allow_app_title
                    .or_else(|| existing.as_ref().and_then(|m| m.allow_app_title)),
                updated_at: Some(timestamp()),
                unknown_fields: existing
                    .as_ref()
                    .map(|m| m.unknown_fields.clone())
                    .unwrap_or_default(),
            };
            if options.prune_helpers {
                metadata.repositories.retain(|item| {
                    item.role != RepositoryRole::Helper
                        || metadata.helper_repos.contains(&item.name)
                });
            }
            merge_identities(&mut metadata, active_identities, &self.progress)?;
            merge_identities(&mut metadata, helper_identities, &self.progress)?;
            validate_recorded(&workspace, &mut metadata)?;
            journal.snapshot(&store::metadata_path(&workspace))?;
            reconcile_guidance(
                &workspace,
                &mut metadata,
                &mut journal,
                options.agents_file,
                options.description.as_deref(),
            )?;
            let _saving = self.progress.phase("Saving workspace metadata");
            store::write(&workspace, &metadata)?;
            Ok(metadata)
        })();
        if let Err(error) = &result {
            if let Err(rollback) = journal.rollback() {
                return Err(WorkspaceError::PartialCleanup(format!(
                    "{error}; {rollback}"
                )));
            }
        } else if let Err(error) = journal.commit(None) {
            return Err(WorkspaceError::PartialCleanup(error.to_string()));
        }
        result
    }

    pub fn create(
        &self,
        name: &str,
        options: CreateOptions,
    ) -> Result<WorkspaceMetadata, WorkspaceError> {
        self.new_workspace(name, options)
    }

    pub fn prepare_terminal_launcher(
        &self,
        name: &str,
        shell: &str,
        file_name: &str,
    ) -> Result<PathBuf, WorkspaceError> {
        if !matches!(
            file_name,
            "launch-linux-terminal.sh" | "launch-macos-terminal.sh"
        ) {
            return Err(WorkspaceError::InvalidInput(
                "unsupported terminal launcher filename".into(),
            ));
        }
        let workspace = self.workspace_path(name)?;
        let _lock = crate::locking::acquire(&workspace)?;
        validate_boundaries(&workspace)?;
        reject_pending_removal(&workspace)?;
        let mut metadata = self.read_for_update(&workspace, name)?;
        let relative = Path::new(crate::model::METADATA_DIRECTORY)
            .join(file_name)
            .to_string_lossy()
            .into_owned();
        if !can_generate(&workspace, &mut metadata, &relative)? {
            return Err(WorkspaceError::Unmanaged(format!(
                "preserving {}; move the unowned or edited launcher aside before reopening",
                workspace.join(&relative).display()
            )));
        }
        let mut journal = LifecycleJournal::new(&workspace, "launching");
        journal.snapshot(&workspace.join(&relative))?;
        journal.snapshot(&store::metadata_path(&workspace))?;
        let result = (|| {
            let launcher = crate::integrations::write_terminal_launcher_script(
                &workspace,
                metadata.effective_launch_command.as_deref(),
                shell,
                file_name,
            )?;
            record_generated(&workspace, &mut metadata, &relative)?;
            store::write(&workspace, &metadata)?;
            Ok::<PathBuf, WorkspaceError>(launcher)
        })();
        if let Err(error) = &result {
            if let Err(rollback) = journal.rollback() {
                return Err(WorkspaceError::PartialCleanup(format!(
                    "{error}; {rollback}"
                )));
            }
        } else if let Err(error) = journal.commit(None) {
            return Err(WorkspaceError::PartialCleanup(error.to_string()));
        }
        result
    }

    pub fn inspect_for_open(&self, name: &str) -> Result<WorkspaceMetadata, WorkspaceError> {
        let workspace = self.workspace_path(name)?;
        validate_boundaries(&workspace)?;
        reject_pending_removal(&workspace)?;
        let mut metadata = self.read_for_update(&workspace, name)?;
        validate_recorded(&workspace, &mut metadata)?;
        Ok(metadata)
    }

    pub fn prepare_terminal_launcher_for_open(
        &self,
        name: &str,
        launch_command: Option<&str>,
        shell: &str,
        file_name: &str,
    ) -> Result<PathBuf, WorkspaceError> {
        if !matches!(
            file_name,
            "launch-linux-terminal.sh"
                | "launch-linux-terminal-no-neovim.sh"
                | "launch-macos-terminal.sh"
                | "launch-macos-terminal-no-neovim.sh"
        ) {
            return Err(WorkspaceError::InvalidInput(
                "unsupported terminal launcher filename".into(),
            ));
        }
        let workspace = self.workspace_path(name)?;
        let _lock = crate::locking::acquire(&workspace)?;
        let metadata = self.inspect_for_open(name)?;
        let workspace = PathBuf::from(&metadata.path);
        let relative = Path::new(crate::model::METADATA_DIRECTORY).join(file_name);
        let launcher = workspace.join(&relative);
        reject_parent_redirects(&launcher, &workspace)?;
        paths::reject_redirect(&launcher)?;
        let desired = crate::integrations::terminal_launcher_script_contents(
            &workspace,
            launch_command,
            shell,
        );
        match fs::read(&launcher) {
            Ok(current) if current == desired => {
                ensure_launcher_executable(&launcher)?;
                return Ok(launcher);
            }
            Ok(current) => {
                let recorded = metadata
                    .generated_files
                    .get(&relative.to_string_lossy().into_owned());
                let current_fingerprint = helpers::bytes_fingerprint(&current);
                if recorded != Some(&current_fingerprint)
                    && !crate::integrations::is_generated_terminal_launcher(&current)
                {
                    return Err(WorkspaceError::Unmanaged(format!(
                        "preserving {}; move the unowned or edited launcher aside before reopening",
                        launcher.display()
                    )));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        fs::create_dir_all(launcher.parent().unwrap())?;
        crate::persistence::atomic_write(&launcher, &desired)?;
        ensure_launcher_executable(&launcher)?;
        Ok(launcher)
    }

    pub fn update(
        &self,
        name: &str,
        mut options: UpdateOptions,
    ) -> Result<WorkspaceMetadata, WorkspaceError> {
        let _phase = self.progress.phase(format!("Updating workspace {name}"));
        let validating = self.progress.phase("Validating repositories and workspace");
        let workspace = self.workspace_path(name)?;
        let _lock = if options.dry_run {
            None
        } else {
            Some(crate::locking::acquire(&workspace)?)
        };
        if !options.dry_run {
            fs::create_dir_all(&self.work_root)?;
        }
        validate_boundaries(&workspace)?;
        reject_pending_removal(&workspace)?;
        let mut metadata = self.read_for_update(&workspace, name)?;
        validate_recorded(&workspace, &mut metadata)?;
        let template_explicit =
            options.resume_command_template.is_some() || options.start_command_template.is_some();
        let persist = options
            .persist_agent_session
            .unwrap_or(metadata.persist_agent_session);
        if options.agent.is_some() && template_explicit {
            return Err(WorkspaceError::InvalidInput(
                "--agent cannot be combined with command templates".into(),
            ));
        }
        if !persist
            && (options.agent_session_id.is_some()
                || options.agent_session_name.is_some()
                || template_explicit)
        {
            return Err(WorkspaceError::InvalidInput(
                "session identity and template parameters require --persist-agent-session".into(),
            ));
        }
        if options.model.as_deref().is_some_and(str::is_empty) {
            return Err(WorkspaceError::InvalidInput(
                "--model must be non-empty".into(),
            ));
        }
        for n in &options.remove_active_repos {
            if !metadata
                .active_repos
                .iter()
                .any(|v| v.eq_ignore_ascii_case(n))
            {
                return Err(WorkspaceError::Unmanaged(n.clone()));
            }
        }
        for n in &options.remove_helper_repos {
            if !metadata
                .helper_repos
                .iter()
                .any(|v| v.eq_ignore_ascii_case(n))
            {
                return Err(WorkspaceError::Unmanaged(n.clone()));
            }
        }
        let helper_mode = options.helper_mode.unwrap_or(metadata.helper_mode);
        if helper_mode != metadata.helper_mode
            && metadata.helper_repos.iter().any(|name| {
                !options
                    .remove_helper_repos
                    .iter()
                    .any(|remove| remove.eq_ignore_ascii_case(name))
            })
        {
            return Err(WorkspaceError::InvalidInput("helper mode cannot change while helpers are retained; remove helpers first, then re-add with the desired mode".into()));
        }
        if options
            .branch
            .as_ref()
            .is_some_and(|branch| branch != &metadata.branch)
            && metadata
                .active_repos
                .iter()
                .any(|name| !options.remove_active_repos.contains(name))
        {
            return Err(WorkspaceError::InvalidInput(
                "cannot change the branch of retained worktrees".into(),
            ));
        }
        let mut active_identities = resolve_repositories(
            &options.add_active_repos,
            &workspace,
            RepositoryRole::Active,
            helper_mode,
        )?;
        let helper_identities = resolve_repositories(
            &options.add_helper_repos,
            &workspace,
            RepositoryRole::Helper,
            helper_mode,
        )?;
        preflight_add(Some(&metadata), &active_identities)?;
        preflight_add(Some(&metadata), &helper_identities)?;
        options.add_active_repos = active_identities
            .iter()
            .map(|item| PathBuf::from(&item.source))
            .collect();
        options.add_helper_repos = helper_identities
            .iter()
            .map(|item| PathBuf::from(&item.source))
            .collect();
        if repository_paths_overlap(&options.add_active_repos, &options.add_helper_repos)
            || active_identities.iter().any(|item| {
                metadata.repositories.iter().any(|owned| {
                    owned.role == RepositoryRole::Helper
                        && same_identity_path(Path::new(&item.source), Path::new(&owned.source))
                })
            })
            || helper_identities.iter().any(|item| {
                metadata.repositories.iter().any(|owned| {
                    owned.role == RepositoryRole::Active
                        && same_identity_path(Path::new(&item.source), Path::new(&owned.source))
                })
            })
        {
            return Err(WorkspaceError::InvalidInput(
                "a repository cannot be both active and helper".into(),
            ));
        }
        for source in &options.add_active_repos {
            let source = canonical_repository_source(source)?;
            let name = source.file_name().unwrap().to_string_lossy();
            if options
                .remove_active_repos
                .iter()
                .any(|value| value.eq_ignore_ascii_case(&name))
            {
                return Err(WorkspaceError::InvalidInput(
                    "an active repository cannot be added and removed together".into(),
                ));
            }
        }
        for source in &options.add_helper_repos {
            let source = canonical_repository_source(source)?;
            let name = source.file_name().unwrap().to_string_lossy();
            if options
                .remove_helper_repos
                .iter()
                .any(|value| value.eq_ignore_ascii_case(&name))
            {
                return Err(WorkspaceError::InvalidInput(
                    "a helper repository cannot be added and removed together".into(),
                ));
            }
            let destination = workspace.join("helpers").join(source.file_name().unwrap());
            if destination.symlink_metadata().is_ok()
                && !metadata
                    .helper_repos
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case(&name))
            {
                return Err(WorkspaceError::Unmanaged(destination.display().to_string()));
            }
            if destination.symlink_metadata().is_ok() && metadata.helper_mode != helper_mode {
                return Err(WorkspaceError::InvalidInput(
                    "changing helper mode requires replacing existing helpers".into(),
                ));
            }
        }
        let branch = options.branch.unwrap_or_else(|| metadata.branch.clone());
        let removed_branch = metadata.branch.clone();
        for name in &options.remove_active_repos {
            if let Some(identity) = metadata.repositories.iter().find(|item| {
                item.role == RepositoryRole::Active && item.name.eq_ignore_ascii_case(name)
            }) {
                gitops::preflight_remove_worktree(Path::new(&identity.destination), options.force)?;
            }
        }
        if options.dry_run {
            return Ok(metadata);
        }
        drop(validating);
        let mut journal = LifecycleJournal::new(&workspace, "updating");
        journal.progress = self.progress.clone();
        journal.snapshot(&store::metadata_path(&workspace))?;
        let mut removal_metadata = metadata.clone();
        let result = (|| {
            metadata.branch = branch;
            metadata.helper_mode = helper_mode;
            if let Some(icon) = options.icon {
                metadata.icon = Some(icon);
            }
            if let Some(color) = options.tab_color {
                metadata.tab_color = Some(color);
            }
            if let Some(allow) = options.allow_app_title {
                metadata.allow_app_title = Some(allow);
            }
            if let Some(work_item) = &options.work_item {
                metadata.work_item = (!work_item.is_empty()).then(|| work_item.clone());
            }
            if let Some(shell) = &options.shell {
                metadata.shell = Some(shell.clone());
            }
            if let Some(launch_command) = &options.launch_command {
                metadata.launch_command = Some(launch_command.clone());
            }
            if let Some(model) = &options.model {
                metadata.model = Some(model.clone());
            }
            if let Some(agent) = &options.agent {
                metadata.agent = Some(agent.clone());
                metadata.resume_command_template = None;
                metadata.start_command_template = None;
                metadata.agency = false;
                metadata.yolo = false;
            }
            if let Some(agency) = options.agency {
                metadata.agency = agency;
            }
            if let Some(yolo) = options.yolo {
                metadata.yolo = yolo;
            }
            if let Some(persist) = options.persist_agent_session {
                metadata.persist_agent_session = persist;
            }
            if let Some(session_id) = &options.agent_session_id {
                metadata.agent_session_id = Some(session_id.clone());
            }
            if let Some(session_name) = &options.agent_session_name {
                metadata.agent_session_name = Some(session_name.clone());
            }
            if let Some(template) = &options.resume_command_template {
                metadata.resume_command_template = Some(template.clone());
                metadata.agent = None;
                metadata.agency = false;
                metadata.yolo = false;
            }
            if let Some(template) = &options.start_command_template {
                metadata.start_command_template = Some(template.clone());
                metadata.agent = None;
                metadata.agency = false;
                metadata.yolo = false;
            }
            if let Some(neovim) = options.neovim {
                metadata.neovim = neovim;
            }
            if let Some(script) = &options.neovim_layout_script {
                metadata.neovim_layout_script = Some(script.clone());
            }
            let base_launch_command = if options.launch_command.is_some() {
                options.launch_command.as_deref()
            } else if options.agent.is_some() && metadata.agent.is_some() {
                None
            } else {
                metadata
                    .launch_command
                    .as_deref()
                    .or(metadata.effective_launch_command.as_deref())
            };
            let base_launch_command = if options.agency == Some(false) {
                base_launch_command.map(crate::session::remove_agency_prefix)
            } else {
                base_launch_command.map(str::to_owned)
            };
            let registry = crate::agents::AgentRegistry::load()
                .map_err(|e| WorkspaceError::InvalidInput(e.to_string()))?;
            let base_request = crate::session::EffectiveLaunchCommandRequest {
                launch_command: base_launch_command.unwrap_or_default(),
                model: metadata.model.clone(),
                persist_agent_session: false,
                agent_session_id: String::new(),
                agent_session_name: String::new(),
                workspace_name: metadata.name.clone(),
                workspace_path: workspace.to_string_lossy().into(),
                resume_command_template: metadata
                    .resume_command_template
                    .clone()
                    .unwrap_or_default(),
                start_command_template: metadata.start_command_template.clone().unwrap_or_default(),
                agent: metadata.agent.clone().unwrap_or_default(),
                agency: metadata.agency,
                yolo: metadata.yolo,
            };
            let base_launch = crate::session::compute_effective_launch_command_with_registry(
                &base_request,
                &registry,
            )?;
            let effective_request = crate::session::EffectiveLaunchCommandRequest {
                persist_agent_session: metadata.persist_agent_session,
                agent_session_id: metadata
                    .agent_session_id
                    .clone()
                    .filter(|id| crate::session::is_valid_session_id(id))
                    .or_else(|| persist.then(crate::session::new_session_id))
                    .unwrap_or_default(),
                agent_session_name: metadata
                    .agent_session_name
                    .clone()
                    .or_else(|| persist.then(|| format!("LOCI: {}", metadata.name)))
                    .unwrap_or_default(),
                ..base_request.clone()
            };
            let effective = crate::session::compute_effective_launch_command_with_registry(
                &effective_request,
                &registry,
            )?;
            for identity in &mut active_identities {
                let source = Path::new(&identity.source);
                let destination = Path::new(&identity.destination);
                if !destination.exists() {
                    journal.add_worktree(
                        source,
                        destination,
                        &metadata.branch,
                        options.base_ref.as_deref(),
                        options.fetch,
                    )?;
                }
                identity.base_ref = gitops::configured_base_ref(
                    source,
                    options.base_ref.as_deref(),
                    options.fetch,
                )?;
            }
            for identity in &helper_identities {
                let destination = Path::new(&identity.destination);
                if !destination.exists() {
                    journal.created_helpers.push(destination.into());
                    journal.record_recovery()?;
                    helpers::add_helper_with_progress(
                        &workspace.join("helpers"),
                        Path::new(&identity.source),
                        helper_mode,
                        &self.progress,
                    )
                    .map_err(|error| {
                        path_error(
                            &format!("add helper from {} to", identity.source),
                            destination,
                            error,
                        )
                    })?;
                }
            }
            for name in &options.remove_active_repos {
                stage_repository(
                    &mut journal,
                    &mut removal_metadata,
                    name,
                    RepositoryRole::Active,
                )?;
            }
            for name in &options.remove_helper_repos {
                stage_repository(
                    &mut journal,
                    &mut removal_metadata,
                    name,
                    RepositoryRole::Helper,
                )?;
            }
            metadata.warnings = removal_metadata.warnings;
            metadata.effective_launch_command =
                if metadata.neovim && prepare_neovim(&workspace, &mut metadata, &mut journal)? {
                    let custom = metadata.neovim_layout_script.as_deref().map(Path::new);
                    let _layout = self.progress.phase("Updating generated Neovim layout");
                    let command = crate::neovim::write_layout(&workspace, &effective, custom)?;
                    record_neovim(&workspace, &mut metadata)?;
                    Some(command)
                } else if metadata.neovim {
                    metadata.effective_launch_command.clone()
                } else {
                    Some(effective.clone())
                };
            metadata.effective_launch_command =
                metadata.effective_launch_command.filter(|v| !v.is_empty());
            metadata.launch_command = (!base_launch.is_empty()).then_some(base_launch);
            if persist {
                if metadata
                    .agent_session_id
                    .as_deref()
                    .is_none_or(|id| !crate::session::is_valid_session_id(id))
                {
                    metadata.agent_session_id = Some(effective_request.agent_session_id.clone());
                }
                if metadata.agent_session_name.is_none() {
                    metadata.agent_session_name =
                        Some(effective_request.agent_session_name.clone());
                }
            }
            metadata.active_repos.retain(|n| {
                !options
                    .remove_active_repos
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(n))
            });
            metadata.helper_repos.retain(|n| {
                !options
                    .remove_helper_repos
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(n))
            });
            metadata.repositories.retain(|item| {
                let names = if item.role == RepositoryRole::Active {
                    &metadata.active_repos
                } else {
                    &metadata.helper_repos
                };
                names.contains(&item.name)
            });
            merge_identities(&mut metadata, active_identities, &self.progress)?;
            merge_identities(&mut metadata, helper_identities, &self.progress)?;
            for s in &options.add_active_repos {
                let name = s.file_name().unwrap().to_string_lossy().into_owned();
                if !metadata
                    .active_repos
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case(&name))
                {
                    metadata.active_repos.push(name);
                }
            }
            for s in &options.add_helper_repos {
                let name = s.file_name().unwrap().to_string_lossy().into_owned();
                if !metadata
                    .helper_repos
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case(&name))
                {
                    metadata.helper_repos.push(name);
                }
            }
            metadata.updated_at = Some(timestamp());
            validate_recorded(&workspace, &mut metadata)?;
            reconcile_guidance(
                &workspace,
                &mut metadata,
                &mut journal,
                options.agents_file,
                options.description.as_deref(),
            )?;
            let _saving = self.progress.phase("Saving workspace metadata");
            store::write(&workspace, &metadata)?;
            Ok(metadata)
        })();
        if let Err(error) = &result {
            if let Err(rollback) = journal.rollback() {
                return Err(WorkspaceError::PartialCleanup(format!(
                    "{error}; {rollback}"
                )));
            }
        } else if let Err(error) =
            journal.commit(options.delete_branch.then_some(removed_branch.as_str()))
        {
            return Err(WorkspaceError::PartialCleanup(error.to_string()));
        }
        result
    }

    fn read_for_update(
        &self,
        workspace: &Path,
        name: &str,
    ) -> Result<WorkspaceMetadata, WorkspaceError> {
        let (mut metadata, legacy) = read_metadata_with_legacy(workspace, name)?;
        // Early v9 writers had repository lists but no ownership records or
        // generated-file fingerprints. Recover only that list-only shape.
        let list_only_v9 = metadata.schema_version == crate::model::CURRENT_SCHEMA_VERSION
            && metadata.generated_files.is_empty();
        if (legacy || list_only_v9) && metadata.repositories.is_empty() {
            for (names, role) in [
                (&metadata.active_repos, RepositoryRole::Active),
                (&metadata.helper_repos, RepositoryRole::Helper),
            ] {
                for name in names {
                    if !paths::validate_component(name) {
                        return Err(WorkspaceError::Unmanaged(name.clone()));
                    }
                    let destination = if role == RepositoryRole::Active {
                        workspace.join(name)
                    } else {
                        workspace.join("helpers").join(name)
                    };
                    let source = match role {
                        RepositoryRole::Active => {
                            let repository = gitops::inspect_removal_repository(&destination)
                                .map_err(|error| {
                                    WorkspaceError::Unmanaged(format!(
                                        "cannot inspect legacy worktree {}: {error}",
                                        destination.display()
                                    ))
                                })?;
                            if !repository.linked
                                || repository
                                    .common
                                    .file_name()
                                    .is_none_or(|name| name != ".git")
                            {
                                return Err(WorkspaceError::Unmanaged(format!(
                                    "cannot establish legacy worktree source: {}",
                                    destination.display()
                                )));
                            }
                            repository.common.parent().unwrap().to_path_buf()
                        }
                        RepositoryRole::Helper if metadata.helper_mode == HelperMode::Junction => {
                            let disk = destination.symlink_metadata().map_err(|error| {
                                path_error("inspect legacy helper", &destination, error)
                            })?;
                            if !helpers::is_link(&disk) {
                                return Err(WorkspaceError::Unmanaged(format!(
                                    "legacy helper is not a junction or symlink: {}",
                                    destination.display()
                                )));
                            }
                            fs::canonicalize(&destination).map_err(|error| {
                                path_error("resolve legacy helper target", &destination, error)
                            })?
                        }
                        RepositoryRole::Helper => {
                            return Err(WorkspaceError::Unmanaged(format!(
                                "cannot establish the original source of legacy helper copy {}; \
                                 metadata was not changed",
                                destination.display()
                            )));
                        }
                    };
                    let source = canonical_repository_source(&source)?;
                    metadata.repositories.push(RepositoryIdentity {
                        name: name.clone(),
                        source: source.to_string_lossy().into_owned(),
                        destination: destination.to_string_lossy().into_owned(),
                        role: role.clone(),
                        helper_mode: (role == RepositoryRole::Helper)
                            .then_some(metadata.helper_mode),
                        base_ref: None,
                        fingerprint: None,
                        unknown_fields: Default::default(),
                    });
                }
            }
        }
        Ok(metadata)
    }

    pub fn get(&self, name: Option<&str>) -> Result<Vec<WorkspaceMetadata>, WorkspaceError> {
        self.get_with_warnings(name).map(|(metadata, _)| metadata)
    }

    pub fn get_with_warnings(
        &self,
        name: Option<&str>,
    ) -> Result<(Vec<WorkspaceMetadata>, Vec<String>), WorkspaceError> {
        if let Some(name) = name {
            let path = self.workspace_path(name)?;
            validate_boundaries(&path)?;
            return Ok((vec![read_metadata(&path, name)?], Vec::new()));
        }
        if !self.work_root.exists() {
            return Ok((Vec::new(), Vec::new()));
        }
        let mut result = Vec::new();
        let mut warnings = Vec::new();
        for entry in fs::read_dir(&self.work_root)? {
            let p = entry?.path();
            if p.is_dir() {
                match store::metadata_path(&p).symlink_metadata() {
                    Ok(_) => {
                        let name = p.file_name().unwrap().to_string_lossy();
                        match validate_boundaries(&p).and_then(|_| read_metadata(&p, &name)) {
                            Ok(metadata) => result.push(metadata),
                            Err(error) => warnings.push(format!(
                                "skipping invalid workspace metadata at {}: {error}",
                                store::metadata_path(&p).display()
                            )),
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        result.sort_by_key(|m| m.name.to_ascii_lowercase());
        warnings.sort();
        Ok((result, warnings))
    }

    /// Return dirty paths from owned worktrees without changing the workspace.
    pub fn removal_dirty_worktrees(&self, name: &str) -> Result<Vec<PathBuf>, WorkspaceError> {
        Ok(self.prepare_removal(name)?.dirty_worktrees)
    }

    pub fn prepare_removal(&self, name: &str) -> Result<RemovalInventory, WorkspaceError> {
        let _phase = self
            .progress
            .phase(format!("Preparing removal inventory for {name}"));
        let workspace = self.workspace_path(name)?;
        full_removal::validate_root(self, &workspace)?;
        let recovery = find_removal_recovery(&workspace)?;
        if recovery
            .as_ref()
            .is_none_or(|journal| journal.removal_scope.is_some())
        {
            return full_removal::prepare(self, name, workspace, recovery);
        }
        validate_boundaries(&workspace)?;
        if same_identity_path(&workspace, &self.code_root) {
            return Err(WorkspaceError::Unmanaged(format!(
                "workspace is the configured source root: {}",
                workspace.display()
            )));
        }
        let metadata_bytes = match fs::read(store::metadata_path(&workspace)) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let mut metadata = metadata_bytes
            .as_ref()
            .map(|_| read_metadata(&workspace, name))
            .transpose()?;
        let recovery = find_removal_recovery(&workspace)?;
        let recovery_bytes = recovery
            .as_ref()
            .map(|journal| fs::read(journal.staging.join("recovery.json")))
            .transpose()?;
        let mut dirty = Vec::new();
        if let Some(journal) = &recovery {
            validate_removal_recovery(journal, &workspace, metadata.as_ref())?;
            for plan in &journal.moved_worktrees {
                if plan.staged.exists() && !plan.staged.join(".git").exists() {
                    dirty.push(plan.staged.clone());
                } else {
                    dirty.extend(gitops::dirty_worktree_paths(&plan.staged)?);
                }
            }
        } else if let Some(metadata) = &mut metadata {
            validate_recorded(&workspace, metadata)?;
            for identity in &metadata.repositories {
                if identity.role == RepositoryRole::Active {
                    let path = Path::new(&identity.destination);
                    gitops::preflight_remove_worktree(path, true)?;
                    dirty.extend(gitops::dirty_worktree_paths(path)?);
                }
            }
        } else {
            reject_unrecorded_candidates(&workspace, None)?;
        }
        dirty.sort();
        dirty.dedup();
        let targets = removal_targets(&workspace, metadata.as_ref())?;
        let orphaned = if !workspace.exists() {
            gitops::stale_worktrees(&self.code_root, &self.work_root)
                .into_iter()
                .filter(|stale| stale.path.parent() == Some(workspace.as_path()))
                .collect()
        } else {
            Vec::new()
        };
        Ok(RemovalInventory {
            dirty_worktrees: dirty,
            user_content: targets.clone(),
            workspace,
            name: name.into(),
            metadata,
            metadata_bytes,
            targets,
            recovery,
            recovery_bytes,
            orphaned,
            full: None,
        })
    }

    /// Remove all contents of the selected workspace, irrespective of creation
    /// ownership metadata. Git registrations and dirty content are checked from
    /// disk. External repositories and link targets are never deletion targets.
    /// Incomplete cleanup retains discoverable recovery tracking.
    /// Legacy workspace lock sidecars are removed only when empty regular files.
    /// If nothing owned remains, return a no-op outcome so callers can still
    /// retry cleanup of external integrations.
    pub fn remove(
        &self,
        name: &str,
        force: bool,
        delete_branch: bool,
    ) -> Result<RemoveOutcome, WorkspaceError> {
        self.remove_prepared(self.prepare_removal(name)?, force, delete_branch, |_| {
            Ok(Vec::new())
        })
    }

    /// Execute a verified inventory. `cleanup` runs before irreversible deletion,
    /// with original metadata (or recovery tracking) retained. Its error rolls
    /// back local staging; its warnings are included in a successful outcome.
    pub fn remove_prepared(
        &self,
        inventory: RemovalInventory,
        force: bool,
        delete_branch: bool,
        cleanup: impl FnOnce(&Path) -> Result<Vec<String>, WorkspaceError>,
    ) -> Result<RemoveOutcome, WorkspaceError> {
        self.remove_prepared_with_options(inventory, force, delete_branch, false, cleanup)
    }

    pub fn remove_prepared_with_options(
        &self,
        inventory: RemovalInventory,
        force: bool,
        delete_branch: bool,
        delete_remote_branch: bool,
        cleanup: impl FnOnce(&Path) -> Result<Vec<String>, WorkspaceError>,
    ) -> Result<RemoveOutcome, WorkspaceError> {
        let _lock = crate::locking::acquire(&inventory.workspace)?;
        if inventory.full.is_some() {
            return full_removal::execute(
                self,
                inventory,
                force,
                delete_branch,
                delete_remote_branch,
                cleanup,
            );
        }
        let _phase = self
            .progress
            .phase(format!("Removing workspace {}", inventory.name));
        let current = self.prepare_removal(&inventory.name)?;
        if current.workspace != inventory.workspace
            || current.metadata_bytes != inventory.metadata_bytes
            || current.recovery_bytes != inventory.recovery_bytes
            || current.targets != inventory.targets
            || current.orphaned != inventory.orphaned
        {
            return Err(WorkspaceError::Unmanaged(format!(
                "removal selection changed; prepare removal again: {}",
                inventory.workspace.display()
            )));
        }
        if !force {
            if let Some(dirty) = current.dirty_worktrees.first() {
                return Err(gitops::GitError::Dirty(dirty.clone()).into());
            }
            if let Some(path) = current.user_content.first() {
                return Err(WorkspaceError::RemovalBlocked {
                    path: path.clone(),
                    reason: "workspace contains user or unverified content".into(),
                    remediation: "review the removal plan and pass --force to discard it".into(),
                });
            }
        }
        let workspace = inventory.workspace;
        if let Some(mut journal) = inventory.recovery {
            journal.progress = self.progress.clone();
            let _recovering = self
                .progress
                .phase("Resuming interrupted workspace removal");
            let warnings = {
                let _settings = self
                    .progress
                    .phase("Updating external integration settings");
                cleanup(&workspace)?
            };
            validate_removal_recovery(&journal, &workspace, inventory.metadata.as_ref())?;
            recheck_staged_dirty(&journal, force)?;
            let orphaned = self.prune_orphaned_worktrees(&inventory.orphaned, delete_branch)?;
            let mut outcome = finish_prepared_removal(&mut journal, warnings)?;
            outcome
                .pending_branch_deletions
                .extend(orphaned.pending_branch_deletions);
            return Ok(outcome);
        }
        let mut metadata = inventory
            .metadata
            .clone()
            .unwrap_or_else(|| WorkspaceMetadata {
                schema_version: crate::model::CURRENT_SCHEMA_VERSION,
                name: inventory.name,
                path: workspace.to_string_lossy().into_owned(),
                ..Default::default()
            });
        let mut journal = LifecycleJournal::new(&workspace, "removing");
        journal.progress = self.progress.clone();
        journal.removal_metadata = Some(metadata.clone());
        journal.removal_delete_branch = delete_branch;
        journal.removal_delete_remote_branch = delete_remote_branch;
        journal.removal_owned_workspace = inventory.metadata.is_some()
            || workspace.join(crate::model::METADATA_DIRECTORY).exists();
        journal.removal_metadata_present = inventory.metadata.is_some();
        metadata
            .warnings
            .extend(legacy_workspace_locks(&workspace)?.1);
        let result = (|| {
            for n in metadata.active_repos.clone() {
                stage_repository(&mut journal, &mut metadata, &n, RepositoryRole::Active)?;
            }
            for n in metadata.helper_repos.clone() {
                stage_repository(&mut journal, &mut metadata, &n, RepositoryRole::Helper)?;
            }
            for path in &inventory.targets {
                let label = if path.parent() == workspace.parent() {
                    "legacy-locks".into()
                } else {
                    format!("files-{}", journal.moved.len())
                };
                journal.stage_path(path, &label)?;
            }
            {
                let _settings = self
                    .progress
                    .phase("Updating external integration settings");
                metadata.warnings.extend(cleanup(&workspace)?);
            }
            // The callback must run before the first irreversible operation,
            // while the original workspace.json remains in place.
            if fs::read(store::metadata_path(&workspace)).ok() != inventory.metadata_bytes {
                return Err(WorkspaceError::Unmanaged(
                    "workspace metadata changed during settings cleanup".into(),
                ));
            }
            journal.removal_committing = true;
            journal.record_recovery()?;
            validate_removal_recovery(&journal, &workspace, inventory.metadata.as_ref())?;
            recheck_staged_dirty(&journal, force)?;
            Ok::<(), WorkspaceError>(())
        })();
        if let Err(error) = result {
            if let Err(rollback) = journal.rollback() {
                return Err(WorkspaceError::PartialCleanup(format!(
                    "{error}; {rollback}"
                )));
            }
            return Err(error);
        }
        let mut orphaned = RemoveOutcome::default();
        if !inventory.orphaned.is_empty() {
            orphaned = self.prune_orphaned_worktrees(&inventory.orphaned, delete_branch)?;
        }
        let had_resources = inventory.metadata.is_some()
            || !journal.moved.is_empty()
            || !journal.moved_worktrees.is_empty()
            || !journal.stale_worktrees.is_empty()
            || workspace.join(crate::model::METADATA_DIRECTORY).exists();
        let mut outcome = finish_prepared_removal(&mut journal, metadata.warnings)?;
        outcome.removed = had_resources || orphaned.removed;
        outcome
            .pending_branch_deletions
            .extend(orphaned.pending_branch_deletions);
        outcome.warnings.extend(orphaned.warnings);
        Ok(outcome)
    }

    /// Remove only missing-directory registrations selected during preparation.
    fn prune_orphaned_worktrees(
        &self,
        selected: &[gitops::StaleWorktree],
        delete_branch: bool,
    ) -> Result<RemoveOutcome, WorkspaceError> {
        let mut removed = false;
        let mut pending_branch_deletions = Vec::new();
        let mut warnings = Vec::new();
        for stale in selected {
            let _phase = self.progress.phase(format!(
                "Cleaning stale worktree registration {}",
                stale.path.display()
            ));
            let repository = self.code_root.join(&stale.repository);
            paths::reject_redirect(&repository)?;
            if stale.path.symlink_metadata().is_ok()
                || !gitops::is_repository_root(&repository)
                || !gitops::has_worktree_registration(&repository, &stale.path)?
                || stale.branch.as_ref().is_some_and(|branch| {
                    !gitops::registered_worktree(&repository, &stale.path, branch).unwrap_or(false)
                })
            {
                return Err(WorkspaceError::PartialCleanup(format!(
                    "orphan registration changed: {}",
                    stale.path.display()
                )));
            }
            match gitops::remove_stale_worktree(
                &repository,
                &stale.path,
                stale.branch.as_deref(),
                delete_branch,
            ) {
                Ok(pending) => {
                    removed = true;
                    pending_branch_deletions.extend(pending);
                }
                Err(error) => warnings.push(format!("stale registration cleanup failed: {error}")),
            }
        }
        if !warnings.is_empty() {
            return Err(WorkspaceError::PartialCleanup(format!(
                "orphan cleanup incomplete (some registrations removed: {removed}): {}",
                warnings.join("; ")
            )));
        }
        Ok(RemoveOutcome {
            removed,
            pending_branch_deletions,
            branch_outcomes: Vec::new(),
            warnings,
        })
    }
}

fn removal_targets(
    workspace: &Path,
    metadata: Option<&WorkspaceMetadata>,
) -> Result<Vec<PathBuf>, WorkspaceError> {
    let runtime = workspace.join(crate::model::METADATA_DIRECTORY);
    let mut targets = Vec::new();
    match fs::read_dir(&runtime) {
        Ok(entries) => {
            for entry in entries {
                let path = entry?.path();
                if path != store::metadata_path(workspace) {
                    targets.push(path);
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    if let Some(metadata) = metadata {
        for relative in metadata.generated_files.keys() {
            let relative = Path::new(relative);
            validate_generated_relative_path(relative)?;
            let path = workspace.join(relative);
            if path.starts_with(&runtime) {
                continue;
            }
            // Repository directories can never be relabeled as generated files.
            if metadata
                .repositories
                .iter()
                .any(|identity| path.starts_with(Path::new(&identity.destination)))
            {
                return Err(WorkspaceError::Unmanaged(format!(
                    "generated ownership overlaps a repository: {}",
                    path.display()
                )));
            }
            reject_parent_redirects(&path, workspace)?;
            match path.symlink_metadata() {
                Ok(disk) if !disk.is_dir() || helpers::is_link(&disk) => targets.push(path),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    targets.extend(legacy_workspace_locks(workspace)?.0);
    targets.sort();
    targets.dedup();
    Ok(targets)
}

fn reject_parent_redirects(path: &Path, root: &Path) -> io::Result<()> {
    let mut parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    while parent != root {
        if !parent.starts_with(root) {
            return Err(io::Error::other(format!("path escapes {}", root.display())));
        }
        paths::reject_redirect(parent)?;
        parent = parent
            .parent()
            .ok_or_else(|| io::Error::other("missing parent"))?;
    }
    paths::reject_redirect(root)
}

fn ensure_launcher_executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)?.permissions();
        if permissions.mode() & 0o111 == 0 {
            permissions.set_mode(permissions.mode() | 0o111);
            fs::set_permissions(path, permissions)?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn reject_pending_removal(workspace: &Path) -> Result<(), WorkspaceError> {
    if let Some(journal) = find_removal_recovery(workspace)? {
        return Err(WorkspaceError::PartialCleanup(format!(
            "finish pending removal before changing the workspace; recovery retained at {}",
            journal.staging.display()
        )));
    }
    Ok(())
}

fn find_removal_recovery(workspace: &Path) -> Result<Option<LifecycleJournal>, WorkspaceError> {
    let root = workspace.parent().unwrap();
    let prefix = format!(
        ".{}.removing.",
        workspace.file_name().unwrap().to_string_lossy()
    );
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut found = None;
    for entry in entries {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with(&prefix) {
            continue;
        }
        let staging = entry.path();
        paths::reject_redirect(&staging)?;
        let path = staging.join("recovery.json");
        paths::reject_redirect(&path)?;
        let bytes = fs::read(&path).map_err(|error| {
            WorkspaceError::PartialCleanup(format!(
                "unresolved removal staging at {}: {error}",
                staging.display()
            ))
        })?;
        let journal: LifecycleJournal = serde_json::from_slice(&bytes).map_err(|error| {
            WorkspaceError::PartialCleanup(format!(
                "invalid removal journal {}: {error}",
                path.display()
            ))
        })?;
        if journal.staging != staging || journal.workspace != workspace || found.is_some() {
            return Err(WorkspaceError::PartialCleanup(format!(
                "ambiguous removal recovery at {}",
                staging.display()
            )));
        }
        found = Some(journal);
    }
    Ok(found)
}

fn validate_removal_recovery(
    journal: &LifecycleJournal,
    workspace: &Path,
    on_disk: Option<&WorkspaceMetadata>,
) -> Result<(), WorkspaceError> {
    let invalid = |detail: &str| {
        WorkspaceError::PartialCleanup(format!(
            "{detail}; recovery retained at {}",
            journal.staging.display()
        ))
    };
    let metadata = journal
        .removal_metadata
        .as_ref()
        .ok_or_else(|| invalid("removal journal has no ownership metadata"))?;
    if !journal.removal_committing {
        return Err(invalid(
            "interrupted reversible staging; restore the recorded paths before retrying",
        ));
    }
    let prefix = format!(
        ".{}.removing.",
        workspace.file_name().unwrap().to_string_lossy()
    );
    if journal.workspace != workspace
        || journal.staging.parent() != workspace.parent()
        || !journal
            .staging
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        || metadata.schema_version != crate::model::CURRENT_SCHEMA_VERSION
        || metadata.name != workspace.file_name().unwrap().to_string_lossy()
        || !same_identity_path(Path::new(&metadata.path), workspace)
        || on_disk.is_some_and(|disk| disk != metadata)
        || !journal.created_worktrees.is_empty()
        || !journal.created_helpers.is_empty()
        || !journal.created_branches.is_empty()
        || !journal.generated.is_empty()
        || journal.remove_workspace_if_empty
    {
        return Err(invalid(
            "removal journal identity does not match the workspace",
        ));
    }
    validate_boundaries(workspace)?;
    paths::reject_redirect(&journal.staging)?;
    paths::reject_redirect(&journal.staging.join("recovery.json"))?;
    validate_repository_lists(workspace, metadata)?;
    if journal.removal_started_worktrees.iter().any(|path| {
        !journal
            .moved_worktrees
            .iter()
            .any(|plan| plan.staged == *path)
    }) {
        return Err(invalid("invalid started worktree removal"));
    }
    reject_unrecorded_candidates(workspace, Some(metadata))?;
    let mut active_seen = std::collections::HashSet::new();
    for identity in &metadata.repositories {
        validate_identity_location(workspace, identity)?;
        if identity.role != RepositoryRole::Active {
            validate_identity(workspace, metadata, identity)?;
            continue;
        }
        let original = Path::new(&identity.destination);
        if original.symlink_metadata().is_ok() {
            return Err(invalid(&format!(
                "repository reappeared at {}",
                original.display()
            )));
        }
        let source = Path::new(&identity.source);
        if !gitops::is_repository_root(source)
            || gitops::has_worktree_registration(source, original)?
                && !journal
                    .stale_worktrees
                    .iter()
                    .any(|(s, p, b)| s == source && p == original && b == &metadata.branch)
        {
            return Err(invalid(&format!(
                "unexpected original Git registration: {}",
                original.display()
            )));
        }
    }
    for plan in &journal.moved_worktrees {
        let identity = metadata
            .repositories
            .iter()
            .find(|identity| {
                identity.role == RepositoryRole::Active
                    && Path::new(&identity.destination) == plan.original
            })
            .ok_or_else(|| invalid("unrecorded staged worktree"))?;
        if !active_seen.insert(plan.original.clone())
            || plan.staged != journal.staging.join("active").join(&identity.name)
        {
            return Err(invalid("invalid or duplicate staged worktree path"));
        }
        reject_parent_redirects(&plan.staged, &journal.staging)?;
        paths::reject_redirect(&plan.staged)?;
        let source = Path::new(&identity.source);
        if plan.staged.symlink_metadata().is_ok() {
            let partial = journal.removal_started_worktrees.contains(&plan.staged)
                && plan.staged.is_dir()
                && plan
                    .staged
                    .join(".git")
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
            if partial {
                if gitops::has_worktree_registration(source, &plan.staged)?
                    && !gitops::registered_worktree(source, &plan.staged, &metadata.branch)?
                {
                    return Err(invalid("partially removed registration branch changed"));
                }
            } else if !gitops::is_expected_worktree(source, &plan.staged, &metadata.branch)
                || !gitops::registered_worktree(source, &plan.staged, &metadata.branch)?
            {
                return Err(invalid(&format!(
                    "staged Git identity changed: {}",
                    plan.staged.display()
                )));
            } else {
                gitops::preflight_remove_worktree(&plan.staged, true)?;
            }
        } else if gitops::has_worktree_registration(source, &plan.staged)?
            && !gitops::registered_worktree(source, &plan.staged, &metadata.branch)?
        {
            return Err(invalid("staged registration branch changed"));
        }
    }
    for (source, path, branch) in &journal.stale_worktrees {
        if !active_seen.insert(path.clone())
            || branch != &metadata.branch
            || !metadata.repositories.iter().any(|identity| {
                identity.role == RepositoryRole::Active
                    && Path::new(&identity.source) == source
                    && Path::new(&identity.destination) == path
            })
            || path.symlink_metadata().is_ok()
            || gitops::has_worktree_registration(source, path)?
                && !gitops::registered_worktree(source, path, branch)?
        {
            return Err(invalid("invalid stale worktree recovery identity"));
        }
    }
    if active_seen.len()
        != metadata
            .repositories
            .iter()
            .filter(|identity| identity.role == RepositoryRole::Active)
            .count()
    {
        return Err(invalid("removal journal omits an active repository"));
    }
    let runtime = workspace.join(crate::model::METADATA_DIRECTORY);
    let mut seen = std::collections::HashSet::new();
    for (staged, original) in &journal.moved {
        let parent = staged
            .parent()
            .ok_or_else(|| invalid("invalid staged path"))?;
        let label = parent.file_name().unwrap_or_default().to_string_lossy();
        let is_file_label = label
            .strip_prefix("files-")
            .is_some_and(|number| number.parse::<usize>().is_ok());
        let runtime_owned = original.parent() == Some(runtime.as_path())
            && original != &store::metadata_path(workspace);
        let generated_owned = metadata.generated_files.keys().any(|relative| {
            validate_generated_relative_path(Path::new(relative)).is_ok()
                && workspace.join(relative) == *original
                && !metadata
                    .repositories
                    .iter()
                    .any(|identity| original.starts_with(Path::new(&identity.destination)))
        });
        let helper = metadata.repositories.iter().find(|identity| {
            identity.role == RepositoryRole::Helper && Path::new(&identity.destination) == original
        });
        let legacy_owned = [
            format!(".{}.lock", metadata.name),
            format!(".{}.vscode-settings.lock", metadata.name),
        ]
        .iter()
        .any(|name| workspace.parent().unwrap().join(name) == *original);
        if parent.parent() != Some(journal.staging.as_path())
            || staged.file_name() != original.file_name()
            || !seen.insert(staged.clone())
            || !(is_file_label && (runtime_owned || generated_owned)
                || label == "helpers" && helper.is_some()
                || label == "legacy-locks" && legacy_owned)
        {
            return Err(invalid(&format!(
                "unowned staged removal path: {}",
                staged.display()
            )));
        }
        reject_parent_redirects(staged, &journal.staging)?;
        reject_parent_redirects(
            original,
            if legacy_owned {
                workspace.parent().unwrap()
            } else {
                workspace
            },
        )?;
        if original.symlink_metadata().is_ok() {
            return Err(invalid(&format!(
                "removal target reappeared: {}",
                original.display()
            )));
        }
        if let Ok(disk) = staged.symlink_metadata() {
            if legacy_owned && (!disk.is_file() || helpers::is_link(&disk) || disk.len() != 0)
                || generated_owned && !runtime_owned && disk.is_dir() && !helpers::is_link(&disk)
            {
                return Err(invalid(&format!(
                    "staged file identity changed: {}",
                    staged.display()
                )));
            }
            if let Some(helper) = helper {
                match helper.helper_mode {
                    Some(HelperMode::Junction)
                        if helpers::is_link(&disk)
                            && same_identity_path(
                                &fs::canonicalize(staged)?,
                                Path::new(&helper.source),
                            ) => {}
                    Some(HelperMode::Copy) if disk.is_dir() && !helpers::is_link(&disk) => {}
                    _ => return Err(invalid("staged helper identity changed")),
                }
            }
        }
    }
    if !removal_targets(workspace, Some(metadata))?.is_empty() {
        return Err(invalid(
            "managed runtime or generated targets appeared after staging",
        ));
    }
    Ok(())
}

fn recheck_staged_dirty(journal: &LifecycleJournal, force: bool) -> Result<(), WorkspaceError> {
    if !force {
        for plan in &journal.moved_worktrees {
            let _checking = journal
                .progress
                .phase(format!("Checking changes in {}", plan.original.display()));
            if plan.staged.exists() && !plan.staged.join(".git").exists() {
                return Err(gitops::GitError::Dirty(plan.staged.clone()).into());
            }
            if let Some(path) = gitops::dirty_worktree_paths(&plan.staged)?
                .into_iter()
                .next()
            {
                return Err(gitops::GitError::Dirty(path).into());
            }
        }
    }
    Ok(())
}

fn finish_prepared_removal(
    journal: &mut LifecycleJournal,
    mut warnings: Vec<String>,
) -> Result<RemoveOutcome, WorkspaceError> {
    let _phase = journal.progress.phase("Finalizing workspace removal");
    let result = (|| -> Result<RemoveOutcome, WorkspaceError> {
        let metadata = journal.removal_metadata.clone().unwrap();
        let mut pending = Vec::new();
        for plan in journal.moved_worktrees.clone() {
            let _removing = journal
                .progress
                .phase(format!("Removing worktree {}", plan.original.display()));
            let identity = metadata
                .repositories
                .iter()
                .find(|identity| Path::new(&identity.destination) == plan.original)
                .unwrap();
            if plan.staged.exists() {
                if !journal.removal_started_worktrees.contains(&plan.staged) {
                    journal.removal_started_worktrees.push(plan.staged.clone());
                    journal.record_recovery()?;
                }
                if gitops::has_worktree_registration(Path::new(&identity.source), &plan.staged)? {
                    pending.extend(gitops::remove_registered_worktree(
                        Path::new(&identity.source),
                        &plan.staged,
                        &metadata.branch,
                        false,
                    )?);
                } else {
                    helpers::remove_path_with_progress(&plan.staged, &journal.progress)?;
                }
            } else if gitops::has_worktree_registration(Path::new(&identity.source), &plan.staged)?
            {
                pending.extend(gitops::remove_stale_worktree(
                    Path::new(&identity.source),
                    &plan.staged,
                    Some(&metadata.branch),
                    false,
                )?);
            }
        }
        for (source, path, branch) in &journal.stale_worktrees {
            if gitops::has_worktree_registration(source, path)? {
                pending.extend(gitops::remove_stale_worktree(
                    source,
                    path,
                    Some(branch),
                    false,
                )?);
            }
        }
        {
            let deleting = journal.progress.entries(format!(
                "Deleting files staged from {}",
                journal.workspace.display()
            ));
            for (staged, _) in &journal.moved {
                helpers::remove_path_counted(staged, &deleting)?;
            }
        }
        if journal.removal_delete_branch {
            for identity in &metadata.repositories {
                if identity.role == RepositoryRole::Active {
                    let _branch = journal
                        .progress
                        .phase(format!("Checking branch cleanup for {}", metadata.branch));
                    pending.extend(gitops::cleanup_removed_worktree_branch(
                        Path::new(&identity.source),
                        &metadata.branch,
                    )?);
                }
            }
        }
        for entry in fs::read_dir(&journal.staging)? {
            let path = entry?.path();
            if path.file_name().unwrap() != "recovery.json" {
                paths::reject_redirect(&path)?;
                if !helpers::remove_empty_directory(&path)? {
                    return Err(WorkspaceError::PartialCleanup(format!(
                        "unresolved staging content: {}",
                        path.display()
                    )));
                }
            }
        }
        // Verify cleanup before deleting the original metadata. The journal
        // retains a typed copy until every finalization operation succeeds.
        validate_removal_recovery(
            journal,
            &journal.workspace,
            match store::read(&journal.workspace) {
                Ok(metadata) => Some(metadata),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            }
            .as_ref(),
        )?;
        if journal.removal_metadata_present {
            for name in ["helpers", ".vscode"] {
                helpers::remove_empty_directory(&journal.workspace.join(name))?;
            }
        }
        match fs::remove_file(store::metadata_path(&journal.workspace)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if journal.removal_owned_workspace {
            let runtime = journal.workspace.join(crate::model::METADATA_DIRECTORY);
            helpers::remove_empty_directory(&runtime)?;
            if runtime.symlink_metadata().is_ok() {
                return Err(WorkspaceError::PartialCleanup(format!(
                    "runtime cleanup remains incomplete: {}",
                    runtime.display()
                )));
            }
            finish_removal(&journal.workspace, &mut warnings)?;
        }
        validate_removal_recovery(journal, &journal.workspace, None)?;
        fs::remove_file(journal.staging.join("recovery.json"))?;
        if let Err(error) = fs::remove_dir(&journal.staging) {
            journal.record_recovery()?;
            return Err(error.into());
        }
        Ok(RemoveOutcome {
            removed: true,
            pending_branch_deletions: pending,
            branch_outcomes: Vec::new(),
            warnings,
        })
    })();
    result.map_err(|error| {
        WorkspaceError::PartialCleanup(format!(
            "{error}; retry removal; recovery retained at {}",
            journal.staging.display()
        ))
    })
}

fn legacy_workspace_locks(workspace: &Path) -> io::Result<(Vec<PathBuf>, Vec<String>)> {
    let name = workspace.file_name().unwrap().to_string_lossy();
    let root = workspace.parent().unwrap();
    let mut selected = Vec::new();
    let mut warnings = Vec::new();
    let paths = [
        root.join(format!(".{name}.lock")),
        root.join(format!(".{name}.vscode-settings.lock")),
    ];
    for path in paths {
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if metadata.is_file() && !helpers::is_link(&metadata) && metadata.len() == 0 {
            selected.push(path);
        } else {
            warnings.push(format!(
                "preserving unowned legacy lock candidate (not an empty regular file): {}",
                path.display()
            ));
        }
    }
    Ok((selected, warnings))
}

fn finish_removal(root: &Path, warnings: &mut Vec<String>) -> Result<(), WorkspaceError> {
    for attempt in 0..3 {
        let mut entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(WorkspaceError::PartialCleanup(error.to_string())),
        };
        match entries.next() {
            Some(Ok(_)) => {
                warnings.push(format!(
                    "preserved unmanaged or modified content in {}",
                    root.display()
                ));
                return Ok(());
            }
            Some(Err(error)) => {
                return Err(WorkspaceError::PartialCleanup(error.to_string()));
            }
            None => {}
        }
        drop(entries);
        match fs::remove_dir(root) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty && attempt < 2 => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => return Err(WorkspaceError::PartialCleanup(error.to_string())),
        }
    }
    unreachable!()
}

fn remove_managed_empty_directories(root: &Path) -> io::Result<()> {
    for name in ["helpers", ".vscode"] {
        helpers::remove_empty_directory(&root.join(name))?;
    }
    helpers::remove_empty_directory(
        &root
            .join(crate::model::METADATA_DIRECTORY)
            .join(crate::neovim::REGISTRY_DIRECTORY),
    )?;
    helpers::remove_empty_directory(root.join(crate::model::METADATA_DIRECTORY).as_path())?;
    Ok(())
}

fn repository_paths_overlap(active: &[PathBuf], helpers: &[PathBuf]) -> bool {
    let active = active
        .iter()
        .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect::<Vec<_>>();
    helpers.iter().any(|helper| {
        let helper = fs::canonicalize(helper).unwrap_or_else(|_| helper.clone());
        active.iter().any(|path| {
            if cfg!(windows) {
                path.to_string_lossy()
                    .eq_ignore_ascii_case(&helper.to_string_lossy())
            } else {
                path == &helper
            }
        })
    })
}

fn read_metadata(workspace: &Path, name: &str) -> Result<WorkspaceMetadata, WorkspaceError> {
    read_metadata_with_legacy(workspace, name).map(|(metadata, _)| metadata)
}

fn read_metadata_with_legacy(
    workspace: &Path,
    name: &str,
) -> Result<(WorkspaceMetadata, bool), WorkspaceError> {
    let (metadata, legacy) = store::read_with_legacy(workspace).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            WorkspaceError::NotFound(name.into())
        } else {
            WorkspaceError::Io(error)
        }
    })?;
    if metadata.name != name || !same_identity_path(Path::new(&metadata.path), workspace) {
        return Err(WorkspaceError::Unmanaged(format!(
            "metadata identity does not match {}",
            workspace.display()
        )));
    }
    Ok((metadata, legacy))
}

fn same_identity_path(left: &Path, right: &Path) -> bool {
    paths::same_identity(left, right).unwrap_or(false)
}

fn resolve_repositories(
    sources: &[PathBuf],
    workspace: &Path,
    role: RepositoryRole,
    mode: HelperMode,
) -> Result<Vec<RepositoryIdentity>, WorkspaceError> {
    let mut resolved: Vec<RepositoryIdentity> = Vec::new();
    for source in sources {
        let source = canonical_repository_source(source)?;
        if !source.is_dir()
            || paths::identity_within(&source, workspace).unwrap_or(false)
            || paths::identity_within(workspace, &source).unwrap_or(false)
            || (role == RepositoryRole::Active && !gitops::is_repository_root(&source))
        {
            return Err(WorkspaceError::InvalidInput(format!(
                "invalid repository source: {}",
                source.display()
            )));
        }
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                WorkspaceError::InvalidInput("repository basename must be valid Unicode".into())
            })?
            .to_owned();
        if !paths::validate_component(&name)
            || matches!(
                name.to_ascii_lowercase().as_str(),
                "helpers" | ".loci" | ".vscode" | "agents.md"
            )
        {
            return Err(WorkspaceError::InvalidInput(format!(
                "reserved or invalid repository name: {name}"
            )));
        }
        let destination = match role {
            RepositoryRole::Active => workspace.join(&name),
            RepositoryRole::Helper => workspace.join("helpers").join(&name),
        };
        if resolved
            .iter()
            .any(|item| item.name.eq_ignore_ascii_case(&name))
        {
            return Err(WorkspaceError::InvalidInput(format!(
                "duplicate repository destination: {}",
                destination.display()
            )));
        }
        resolved.push(RepositoryIdentity {
            name,
            source: source.to_string_lossy().into_owned(),
            destination: destination.to_string_lossy().into_owned(),
            role: role.clone(),
            helper_mode: (role == RepositoryRole::Helper).then_some(mode),
            base_ref: None,
            fingerprint: None,
            unknown_fields: Default::default(),
        });
    }
    Ok(resolved)
}

fn canonical_repository_source(source: &Path) -> Result<PathBuf, WorkspaceError> {
    fs::canonicalize(source)
        .map(|path| paths::normalize_extended_path(&path))
        .map_err(|error| {
            WorkspaceError::InvalidInput(format!(
                "invalid repository source: {} ({error})",
                source.display()
            ))
        })
}

fn path_error(operation: &str, path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("cannot {operation} {}: {error}", path.display()),
    )
}

fn validate_boundaries(workspace: &Path) -> Result<(), WorkspaceError> {
    paths::reject_redirect(workspace)?;
    for child in [crate::model::METADATA_DIRECTORY, "helpers", ".vscode"] {
        paths::reject_redirect(&workspace.join(child))?;
    }
    paths::reject_redirect(&store::metadata_path(workspace))?;
    Ok(())
}

fn validate_identity(
    workspace: &Path,
    metadata: &WorkspaceMetadata,
    identity: &RepositoryIdentity,
) -> Result<(), WorkspaceError> {
    validate_identity_location(workspace, identity)?;
    let expected = PathBuf::from(&identity.destination);
    if identity.role == RepositoryRole::Active {
        paths::reject_redirect(&expected)?;
        if !gitops::is_repository_root(Path::new(&identity.source))
            || !gitops::has_worktree_registration(Path::new(&identity.source), &expected)?
        {
            return Err(WorkspaceError::Unmanaged(format!(
                "recorded worktree registration no longer matches: {}",
                expected.display()
            )));
        }
        // Ownership is the Git registration, not the checked-out branch, so
        // switching branches inside a workspace worktree stays supported.
        if expected.exists() && !gitops::is_owned_worktree(Path::new(&identity.source), &expected) {
            return Err(WorkspaceError::Unmanaged(identity.destination.clone()));
        }
    } else if let Ok(on_disk) = expected.symlink_metadata() {
        if identity.helper_mode != Some(metadata.helper_mode) {
            return Err(WorkspaceError::Unmanaged(format!(
                "recorded helper mode mismatch: {}",
                identity.destination
            )));
        }
        match identity.helper_mode {
            Some(HelperMode::Junction) => {
                if !helpers::is_link(&on_disk)
                    || !same_identity_path(
                        &fs::canonicalize(&expected).map_err(|error| {
                            path_error("resolve recorded helper target", &expected, error)
                        })?,
                        Path::new(&identity.source),
                    )
                {
                    return Err(WorkspaceError::Unmanaged(identity.destination.clone()));
                }
            }
            Some(HelperMode::Copy) if !helpers::is_link(&on_disk) => {}
            _ => return Err(WorkspaceError::Unmanaged(identity.destination.clone())),
        }
    }
    Ok(())
}

fn validate_identity_location(
    workspace: &Path,
    identity: &RepositoryIdentity,
) -> Result<(), WorkspaceError> {
    if !paths::validate_component(&identity.name) {
        return Err(WorkspaceError::Unmanaged(identity.name.clone()));
    }
    let expected = match identity.role {
        RepositoryRole::Active => workspace.join(&identity.name),
        RepositoryRole::Helper => workspace.join("helpers").join(&identity.name),
    };
    if !same_identity_path(Path::new(&identity.destination), &expected)
        || !Path::new(&identity.source).is_absolute()
        || paths::identity_within(Path::new(&identity.source), workspace).unwrap_or(false)
        || paths::identity_within(workspace, Path::new(&identity.source)).unwrap_or(false)
    {
        return Err(WorkspaceError::Unmanaged(identity.destination.clone()));
    }
    if !same_identity_path(
        &fs::canonicalize(&identity.source).map_err(|error| {
            path_error(
                "resolve recorded repository source",
                Path::new(&identity.source),
                error,
            )
        })?,
        Path::new(&identity.source),
    ) {
        return Err(WorkspaceError::Unmanaged(format!(
            "recorded source identity was redirected: {}",
            identity.source
        )));
    }
    Ok(())
}

fn validate_recorded(
    workspace: &Path,
    metadata: &mut WorkspaceMetadata,
) -> Result<(), WorkspaceError> {
    validate_boundaries(workspace)?;
    validate_repository_lists(workspace, metadata)?;
    for identity in &metadata.repositories {
        validate_identity(workspace, metadata, identity)?;
    }
    reject_unrecorded_candidates(workspace, Some(metadata))?;
    Ok(())
}

fn validate_repository_lists(
    workspace: &Path,
    metadata: &WorkspaceMetadata,
) -> Result<(), WorkspaceError> {
    let mut seen = std::collections::HashSet::new();
    let mut sources = std::collections::HashSet::new();
    for identity in &metadata.repositories {
        if !seen.insert(identity.destination.to_ascii_lowercase())
            || !sources.insert(identity.source.to_ascii_lowercase())
        {
            return Err(WorkspaceError::Unmanaged(format!(
                "duplicate ownership identity: {}",
                identity.destination
            )));
        }
        let names = if identity.role == RepositoryRole::Active {
            &metadata.active_repos
        } else {
            &metadata.helper_repos
        };
        if !names.contains(&identity.name) {
            return Err(WorkspaceError::Unmanaged(format!(
                "ownership identity not explicitly listed: {}",
                identity.name
            )));
        }
    }
    let mut names_seen = std::collections::HashSet::new();
    for (names, role) in [
        (&metadata.active_repos, RepositoryRole::Active),
        (&metadata.helper_repos, RepositoryRole::Helper),
    ] {
        for name in names {
            if !paths::validate_component(name) || !names_seen.insert(name.to_ascii_lowercase()) {
                return Err(WorkspaceError::Unmanaged(format!(
                    "duplicate or invalid repository name: {name} in {}",
                    workspace.display()
                )));
            }
            if !metadata
                .repositories
                .iter()
                .any(|item| item.name == *name && item.role == role)
            {
                let path = if role == RepositoryRole::Active {
                    workspace.join(name)
                } else {
                    workspace.join("helpers").join(name)
                };
                return Err(WorkspaceError::Unmanaged(format!(
                    "no recorded repository ownership identity: {}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

fn reject_unrecorded_candidates(
    workspace: &Path,
    metadata: Option<&WorkspaceMetadata>,
) -> Result<(), WorkspaceError> {
    let has_marker = |path: &Path| -> io::Result<bool> {
        match path.join(".git").symlink_metadata() {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    };
    if has_marker(workspace)? {
        return Err(WorkspaceError::Unmanaged(format!(
            "workspace root contains unowned Git administration: {}",
            workspace.join(".git").display()
        )));
    }
    for root in [workspace.to_path_buf(), workspace.join("helpers")] {
        paths::reject_redirect(&root)?;
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let disk = path.symlink_metadata()?;
            let owned = metadata.is_some_and(|metadata| {
                metadata
                    .repositories
                    .iter()
                    .any(|identity| same_identity_path(Path::new(&identity.destination), &path))
            });
            if owned {
                continue;
            }
            let generated = metadata.is_some_and(|metadata| {
                metadata
                    .generated_files
                    .keys()
                    .any(|relative| workspace.join(relative) == path)
            });
            if helpers::is_link(&disk) && !generated {
                // Never follow a redirect to determine whether its target is a repository.
                return Err(WorkspaceError::Unmanaged(format!(
                    "unowned redirected candidate: {}",
                    path.display()
                )));
            }
            if disk.is_dir() && !helpers::is_link(&disk) && has_marker(&path)? {
                return Err(WorkspaceError::Unmanaged(format!(
                    "unrecorded repository candidate (ownership cannot be established): {}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}
fn preflight_add(
    metadata: Option<&WorkspaceMetadata>,
    identities: &[RepositoryIdentity],
) -> Result<(), WorkspaceError> {
    for identity in identities {
        if metadata.is_some_and(|metadata| {
            metadata.repositories.iter().any(|owned| {
                owned.role != identity.role
                    && same_identity_path(Path::new(&owned.source), Path::new(&identity.source))
            })
        }) {
            return Err(WorkspaceError::InvalidInput(
                "a repository cannot be both active and helper".into(),
            ));
        }
        let owned = metadata.and_then(|metadata| {
            metadata
                .repositories
                .iter()
                .find(|item| item.name == identity.name && item.role == identity.role)
        });
        if let Some(owned) = owned {
            if !same_identity_path(Path::new(&owned.source), Path::new(&identity.source))
                || !same_identity_path(
                    Path::new(&owned.destination),
                    Path::new(&identity.destination),
                )
                || owned.helper_mode != identity.helper_mode
            {
                return Err(WorkspaceError::Unmanaged(identity.destination.clone()));
            }
        } else if Path::new(&identity.destination).symlink_metadata().is_ok() {
            return Err(WorkspaceError::Unmanaged(identity.destination.clone()));
        }
    }
    Ok(())
}

fn merge_identities(
    metadata: &mut WorkspaceMetadata,
    identities: Vec<RepositoryIdentity>,
    progress: &crate::progress::Progress,
) -> io::Result<()> {
    for mut identity in identities {
        let names = if identity.role == RepositoryRole::Active {
            &mut metadata.active_repos
        } else {
            &mut metadata.helper_repos
        };
        if !names.contains(&identity.name) {
            names.push(identity.name.clone());
        }
        if metadata
            .repositories
            .iter()
            .any(|item| item.name == identity.name && item.role == identity.role)
        {
            continue;
        }
        if identity.helper_mode == Some(HelperMode::Copy) {
            identity.fingerprint = Some(helpers::tree_fingerprint_with_progress(
                Path::new(&identity.destination),
                progress,
            )?);
        }
        metadata.repositories.push(identity);
    }
    Ok(())
}

fn stage_repository(
    journal: &mut LifecycleJournal,
    metadata: &mut WorkspaceMetadata,
    name: &str,
    role: RepositoryRole,
) -> Result<(), WorkspaceError> {
    let Some(identity) = metadata
        .repositories
        .iter()
        .find(|item| item.name.eq_ignore_ascii_case(name) && item.role == role)
    else {
        return Ok(());
    };
    let path = Path::new(&identity.destination);
    if role == RepositoryRole::Active {
        if path.exists() {
            journal.stage_worktree(path, "active")?;
        } else {
            metadata.warnings.push(format!(
                "removing stale registration for missing checkout: {}",
                path.display()
            ));
            journal.stale_worktrees.push((
                PathBuf::from(&identity.source),
                path.to_path_buf(),
                metadata.branch.clone(),
            ));
            journal.record_recovery()?;
        }
    } else {
        if identity.helper_mode == Some(HelperMode::Copy)
            && path.exists()
            && !identity.fingerprint.as_ref().is_some_and(|expected| {
                helpers::tree_fingerprint_with_progress(path, &journal.progress)
                    .is_ok_and(|actual| actual == *expected)
            })
        {
            metadata.warnings.push(format!(
                "preserving modified or unverified helper copy: {}",
                path.display()
            ));
            return Ok(());
        }
        journal.stage_path(path, "helpers")?;
    }
    Ok(())
}

fn validate_generated_relative_path(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(io::Error::other("invalid generated file ownership path"));
    }
    Ok(())
}

fn generated_path(workspace: &Path, relative: &str) -> io::Result<PathBuf> {
    let path = Path::new(relative);
    validate_generated_relative_path(path)?;
    let full = workspace.join(path);
    let mut current = full.as_path();
    while current != workspace {
        paths::reject_redirect(current)?;
        current = current
            .parent()
            .ok_or_else(|| io::Error::other("generated path escapes workspace"))?;
    }
    Ok(full)
}

fn can_generate(
    workspace: &Path,
    metadata: &mut WorkspaceMetadata,
    relative: &str,
) -> io::Result<bool> {
    let path = match generated_path(workspace, relative) {
        Ok(path) => path,
        Err(error) => {
            metadata
                .warnings
                .push(format!("preserving {relative}: {error}"));
            return Ok(false);
        }
    };
    match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
        Ok(_)
            if metadata
                .generated_files
                .get(relative)
                .is_some_and(|expected| {
                    helpers::file_fingerprint(&path).is_ok_and(|actual| actual == *expected)
                }) =>
        {
            Ok(true)
        }
        Ok(_) => {
            metadata.warnings.push(format!(
                "preserving unowned or modified generated file: {}",
                path.display()
            ));
            Ok(false)
        }
    }
}

fn record_generated(
    workspace: &Path,
    metadata: &mut WorkspaceMetadata,
    relative: &str,
) -> io::Result<()> {
    metadata.generated_files.insert(
        relative.into(),
        helpers::file_fingerprint(&workspace.join(relative))?,
    );
    Ok(())
}

fn reconcile_guidance(
    workspace: &Path,
    metadata: &mut WorkspaceMetadata,
    journal: &mut LifecycleJournal,
    enabled: bool,
    description: Option<&str>,
) -> io::Result<()> {
    let _phase = journal
        .progress
        .phase("Updating generated workspace guidance");
    if enabled {
        if can_generate(workspace, metadata, "AGENTS.md")? {
            let inherited_description = description
                .is_none()
                .then(|| crate::guidance::read_description(workspace, &metadata.name))
                .flatten();
            journal.snapshot(&workspace.join("AGENTS.md"))?;
            crate::guidance::write_agents_file(
                workspace,
                metadata,
                description.or(inherited_description.as_deref()),
            )?;
            record_generated(workspace, metadata, "AGENTS.md")?;
        } else {
            metadata.warnings.push(
                "AGENTS.md was preserved; manually reconcile workspace guidance, or move it aside and rerun to regenerate.".into(),
            );
        }
    }
    if metadata.agent.as_deref() == Some("claude") {
        if enabled {
            if !generated_path(workspace, "AGENTS.md").is_ok_and(|path| path.is_file()) {
                metadata.warnings.push(
                    "CLAUDE.md was not generated: provide a regular, non-redirected AGENTS.md and rerun.".into(),
                );
            } else if can_generate(workspace, metadata, "CLAUDE.md")? {
                journal.snapshot(&workspace.join("CLAUDE.md"))?;
                crate::persistence::atomic_write(
                    &workspace.join("CLAUDE.md"),
                    crate::guidance::CLAUDE_ADAPTER.as_bytes(),
                )?;
                record_generated(workspace, metadata, "CLAUDE.md")?;
            } else {
                metadata.warnings.push(
                    "CLAUDE.md was preserved; add @AGENTS.md outside a code block to import workspace guidance, or move it aside and rerun.".into(),
                );
            }
        }
    } else if metadata.generated_files.contains_key("CLAUDE.md") {
        if can_generate(workspace, metadata, "CLAUDE.md")? {
            journal.stage_path(&workspace.join("CLAUDE.md"), "claude-adapter")?;
            metadata.generated_files.remove("CLAUDE.md");
        } else {
            metadata.warnings.push(
                "CLAUDE.md is no longer needed for the selected agent; review and remove it manually if desired.".into(),
            );
        }
    }
    Ok(())
}

fn neovim_files() -> Vec<String> {
    [crate::neovim::LAYOUT_FILE, crate::neovim::BOOTSTRAP_FILE]
        .into_iter()
        .map(|name| {
            Path::new(crate::model::METADATA_DIRECTORY)
                .join(name)
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn prepare_neovim(
    workspace: &Path,
    metadata: &mut WorkspaceMetadata,
    journal: &mut LifecycleJournal,
) -> io::Result<bool> {
    let files = neovim_files();
    let mut writable = true;
    for relative in &files {
        writable &= can_generate(workspace, metadata, relative)?;
    }
    if writable {
        for relative in files {
            journal.snapshot(&workspace.join(relative))?;
        }
    }
    Ok(writable)
}

fn record_neovim(workspace: &Path, metadata: &mut WorkspaceMetadata) -> io::Result<()> {
    for relative in neovim_files() {
        record_generated(workspace, metadata, &relative)?;
    }
    Ok(())
}
fn timestamp() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = duration.as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_date(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        day_seconds / 3_600,
        day_seconds / 60 % 60,
        day_seconds % 60,
        duration.subsec_millis()
    )
}

fn civil_date(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

#[cfg(test)]
mod transaction_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn last_recovery_file_and_directory_failures_remain_discoverable() {
        use std::os::windows::fs::OpenOptionsExt;
        for block_directory in [false, true] {
            let root = tempfile::tempdir_in("target").unwrap();
            let service = WorkspaceService::new(root.path(), root.path().join("work"));
            let metadata = service
                .create(
                    "demo",
                    CreateOptions {
                        no_active_repos: true,
                        ..Default::default()
                    },
                )
                .unwrap();
            let workspace = service.workspace_path("demo").unwrap();
            let mut journal = LifecycleJournal::new(&workspace, "removing");
            journal.removal_metadata = Some(metadata);
            journal.removal_committing = true;
            journal.removal_owned_workspace = true;
            journal.record_recovery().unwrap();
            let recovery = journal.staging.join("recovery.json");
            let blocked = if block_directory {
                &journal.staging
            } else {
                &recovery
            };
            let blocker = fs::OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(0x02000000)
                .open(blocked)
                .unwrap();
            assert!(finish_prepared_removal(&mut journal, Vec::new()).is_err());
            assert!(!store::metadata_path(&workspace).exists());
            assert!(recovery.is_file());
            drop(blocker);
            assert!(service.remove("demo", true, false).unwrap().removed);
            assert!(!journal.staging.exists());
        }
    }

    #[cfg(windows)]
    #[test]
    fn final_directory_cleanup_failure_is_reported() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir_in("target").unwrap();
        let workspace = root.path().join("demo");
        fs::create_dir(&workspace).unwrap();
        let blocker = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(0x02000000) // FILE_FLAG_BACKUP_SEMANTICS opens directories.
            .open(&workspace)
            .unwrap();
        assert!(matches!(
            finish_removal(&workspace, &mut Vec::new()),
            Err(WorkspaceError::PartialCleanup(_))
        ));
        assert!(workspace.exists());
        drop(blocker);
        finish_removal(&workspace, &mut Vec::new()).unwrap();
        assert!(!workspace.exists());
    }

    #[test]
    fn runtime_namespace_is_restored_as_a_single_journal_entry() {
        let root = tempfile::tempdir_in("target").unwrap();
        let workspace = root.path().join("demo");
        let runtime = workspace.join(crate::model::METADATA_DIRECTORY);
        fs::create_dir_all(runtime.join("nvim-instances")).unwrap();
        fs::write(runtime.join("workspace.json"), "metadata").unwrap();
        fs::write(runtime.join("nvim-instances").join("log"), "runtime").unwrap();
        let mut journal = LifecycleJournal::new(&workspace, "test");
        journal.stage_path(&runtime, "runtime").unwrap();
        assert_eq!(journal.moved.len(), 1);
        assert!(!runtime.exists());
        journal.rollback().unwrap();
        assert_eq!(
            fs::read_to_string(runtime.join("workspace.json")).unwrap(),
            "metadata"
        );
        assert_eq!(
            fs::read_to_string(runtime.join("nvim-instances").join("log")).unwrap(),
            "runtime"
        );
        assert!(!journal.staging.exists());
    }

    #[test]
    fn failed_restore_retains_the_only_backup_and_recovery_record() {
        let root = tempfile::tempdir_in("target").unwrap();
        let workspace = root.path().join("demo");
        fs::create_dir(&workspace).unwrap();
        let original = workspace.join("owned.txt");
        fs::write(&original, "original bytes").unwrap();
        let mut journal = LifecycleJournal::new(&workspace, "test");
        journal.stage_path(&original, "generated").unwrap();
        fs::write(&original, "new occupant").unwrap();
        let error = journal.rollback().unwrap_err();
        assert!(error.to_string().contains("recovery retained"));
        assert_eq!(fs::read_to_string(&original).unwrap(), "new occupant");
        assert_eq!(
            fs::read_to_string(journal.staging.join("generated").join("owned.txt")).unwrap(),
            "original bytes"
        );
        assert!(journal.staging.join("recovery.json").is_file());
    }

    #[cfg(windows)]
    #[test]
    fn partial_commit_retains_recovery_record_and_reports_failure() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir_in("target").unwrap();
        let workspace = root.path().join("demo");
        fs::create_dir(&workspace).unwrap();
        let original = workspace.join("owned.txt");
        fs::write(&original, "original bytes").unwrap();
        let mut journal = LifecycleJournal::new(&workspace, "test");
        journal.stage_path(&original, "generated").unwrap();
        let staging = journal.staging.clone();
        let staged = staging.join("generated").join("owned.txt");
        let blocker = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&staged)
            .unwrap();
        assert!(journal.commit(None).is_err());
        assert_eq!(fs::read_to_string(staged).unwrap(), "original bytes");
        assert!(staging.join("recovery.json").is_file());
        drop(blocker);
    }
}
