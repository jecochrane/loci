//! Directory-scoped removal, independent of creation ownership metadata.

use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    directory: bool,
    link: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Scope {
    entries: Vec<Entry>,
    repositories: Vec<gitops::RemovalRepository>,
    present: bool,
}

pub(super) struct Inventory {
    scope: Scope,
    warnings: Vec<String>,
}

fn within(path: &Path, root: &Path) -> bool {
    paths::identity_within(path, root).unwrap_or(false)
}

pub(super) fn validate_root(
    service: &WorkspaceService,
    workspace: &Path,
) -> Result<(), WorkspaceError> {
    for ancestor in workspace.ancestors() {
        paths::reject_redirect(ancestor)?;
    }
    if same_identity_path(workspace, &service.work_root)
        || within(&service.code_root, workspace)
        || directories::BaseDirs::new().is_some_and(|base| within(base.home_dir(), workspace))
    {
        return Err(WorkspaceError::RemovalBlocked {
            path: workspace.to_path_buf(),
            reason: "the selected directory overlaps a protected root".into(),
            remediation: "choose the specific LOCI directory beneath --work-root".into(),
        });
    }
    Ok(())
}

#[cfg(test)]
fn scan(workspace: &Path) -> Result<Scope, WorkspaceError> {
    scan_with_progress(workspace, &crate::progress::Progress::default())
}

fn scan_with_progress(
    workspace: &Path,
    progress: &crate::progress::Progress,
) -> Result<Scope, WorkspaceError> {
    let phase = progress.entries(format!("Scanning workspace {}", workspace.display()));
    fn visit(
        path: &Path,
        scope: &mut Scope,
        phase: &crate::progress::Phase,
    ) -> Result<(), WorkspaceError> {
        let disk = path.symlink_metadata()?;
        let link = helpers::is_link(&disk);
        scope.entries.push(Entry {
            path: path.into(),
            directory: disk.is_dir(),
            link,
        });
        phase.advance();
        if !disk.is_dir() || link {
            return Ok(());
        }
        match path.join(".git").symlink_metadata() {
            Ok(_) => scope
                .repositories
                .push(gitops::inspect_removal_repository(path)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if path.join("HEAD").is_file()
                    && path.join("objects").is_dir()
                    && path.join("refs").is_dir()
                {
                    let repo = gitops::inspect_removal_repository(path)?;
                    let bare = repo.bare;
                    scope.repositories.push(repo);
                    if bare {
                        return Ok(());
                    }
                }
            }
            Err(error) => return Err(error.into()),
        }
        let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            // Git administration is removed with its enclosing repository, not
            // interpreted as additional working copies.
            if entry.file_name() != ".git" {
                visit(&entry.path(), scope, phase)?;
            }
        }
        Ok(())
    }
    let mut scope = Scope {
        entries: Vec::new(),
        repositories: Vec::new(),
        present: false,
    };
    match workspace.symlink_metadata() {
        Ok(disk) if disk.is_dir() && !helpers::is_link(&disk) => {
            scope.present = true;
            visit(workspace, &mut scope, &phase)?;
        }
        Ok(_) => {
            return Err(WorkspaceError::InvalidInput(format!(
                "workspace is not a regular directory: {}",
                workspace.display()
            )))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(scope),
        Err(error) => return Err(error.into()),
    }
    for repo in &scope.repositories {
        if within(&repo.common, workspace) {
            if repo
                .registrations
                .iter()
                .any(|path| !within(path, workspace))
            {
                return Err(WorkspaceError::RemovalBlocked {
                    path: repo.path.clone(),
                    reason: "this repository supplies Git administration to a checkout outside the workspace".into(),
                    remediation: "remove or relocate the external checkout first".into(),
                });
            }
        } else if repo.linked {
            gitops::preflight_remove_worktree(&repo.path, true)?;
        } else if !scope.repositories.iter().any(|parent| {
            parent.submodules.contains(&repo.path) && within(&repo.admin, &parent.admin)
        }) {
            return Err(WorkspaceError::RemovalBlocked {
                path: repo.path.clone(),
                reason:
                    "the repository uses external Git administration that could not be verified"
                        .into(),
                remediation: "repair or unregister the repository before retrying removal".into(),
            });
        }
    }
    Ok(scope)
}

fn external(repo: &gitops::RemovalRepository, workspace: &Path) -> bool {
    repo.linked && !within(&repo.common, workspace)
}

fn dirty_with_progress(
    scope: &Scope,
    progress: &crate::progress::Progress,
) -> Result<Vec<PathBuf>, WorkspaceError> {
    let mut paths = Vec::new();
    for repo in &scope.repositories {
        if !repo.bare {
            let _phase = progress.phase(format!("Checking changes in {}", repo.path.display()));
            paths.extend(gitops::dirty_worktree_paths(&repo.path)?);
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn user_content(
    scope: &Scope,
    workspace: &Path,
    metadata: Option<&WorkspaceMetadata>,
) -> Vec<PathBuf> {
    let parents: std::collections::BTreeSet<_> = scope
        .entries
        .iter()
        .filter_map(|entry| entry.path.parent().map(Path::to_path_buf))
        .collect();
    let generated: std::collections::BTreeMap<_, _> = metadata
        .into_iter()
        .flat_map(|metadata| metadata.generated_files.iter())
        .filter_map(|(relative, fingerprint)| {
            generated_path(workspace, relative)
                .ok()
                .map(|path| (path, fingerprint))
        })
        .collect();
    let mut result = Vec::new();
    for entry in &scope.entries {
        if entry.path == workspace
            || scope
                .repositories
                .iter()
                .any(|repo| entry.path.starts_with(&repo.path))
            || (entry.directory && !entry.link && parents.contains(&entry.path))
        {
            continue;
        }
        if !entry.link && !entry.directory {
            if metadata.is_some() && entry.path == store::metadata_path(workspace) {
                continue;
            }
            if generated.get(&entry.path).is_some_and(|expected| {
                helpers::file_fingerprint(&entry.path).is_ok_and(|actual| actual == **expected)
            }) {
                continue;
            }
        }
        result.push(entry.path.clone());
    }
    result.sort();
    result
}

pub(super) fn prepare(
    service: &WorkspaceService,
    name: &str,
    workspace: PathBuf,
    recovery: Option<LifecycleJournal>,
) -> Result<RemovalInventory, WorkspaceError> {
    let _phase = service
        .progress
        .phase(format!("Inspecting removal safety for {name}"));
    let (mut scope, dirty_worktrees) = if let Some(journal) = &recovery {
        validate(journal)?;
        let scope = journal.removal_scope.as_ref().unwrap().clone();
        let dirty = if journal.removal_committing {
            staged_dirty(journal)?
        } else {
            // An interrupted staging operation must be restored, not committed
            // based on a partly prepared inventory.
            vec![workspace.clone()]
        };
        (scope, dirty)
    } else {
        let scope = scan_with_progress(&workspace, &service.progress)?;
        let _checking = service.progress.phase("Checking repository changes");
        let dirty = dirty_with_progress(&scope, &service.progress)?;
        (scope, dirty)
    };
    let recovery_bytes = recovery
        .as_ref()
        .map(|journal| fs::read(journal.staging.join("recovery.json")))
        .transpose()?;
    let mut orphaned: Vec<_> = if recovery.is_none() {
        gitops::stale_worktrees(&service.code_root, &service.work_root)
            .into_iter()
            .filter(|stale| within(&stale.path, &workspace))
            .collect()
    } else {
        Vec::new()
    };
    let mut warnings = Vec::new();
    let mut ownership = None;
    if recovery.is_none() {
        let metadata = store::metadata_path(&workspace);
        let regular = metadata
            .symlink_metadata()
            .is_ok_and(|disk| disk.is_file() && !helpers::is_link(&disk))
            && metadata.parent().is_some_and(|parent| {
                parent
                    .symlink_metadata()
                    .is_ok_and(|disk| !helpers::is_link(&disk))
            });
        if regular {
            match read_metadata(&workspace, name) {
                Ok(metadata) => {
                    for identity in &metadata.repositories {
                        let path = Path::new(&identity.destination);
                        let source = Path::new(&identity.source);
                        if identity.role == RepositoryRole::Active {
                            if let Some(repo) = scope
                                .repositories
                                .iter_mut()
                                .find(|repo| same_identity_path(&repo.path, path))
                            {
                                repo.base_ref = identity.base_ref.clone();
                                if repo.branch.as_deref() != Some(metadata.branch.as_str()) {
                                    repo.preserve_reason = Some(format!(
                                        "worktree is not on the workspace branch {}",
                                        metadata.branch
                                    ));
                                }
                            }
                        }
                        if identity.role != RepositoryRole::Active
                            || !within(path, &workspace)
                            || within(source, &workspace)
                            || path.exists()
                        {
                            continue;
                        }
                        match gitops::missing_checkout_registration(source, path) {
                            Ok(Some(mut stale))
                                if !orphaned
                                    .iter()
                                    .any(|entry| same_identity_path(&entry.path, path)) =>
                            {
                                stale.base_ref = identity.base_ref.clone();
                                orphaned.push(stale)
                            }
                            Ok(_) => {}
                            Err(error) => warnings.push(format!(
                                "could not verify metadata's missing-checkout hint {}: {error}",
                                path.display()
                            )),
                        }
                    }
                    ownership = Some(metadata);
                }
                Err(error) => warnings.push(format!(
                    "ignoring invalid workspace metadata during directory removal: {error}"
                )),
            }
        }
    }
    legacy_workspace_locks(&workspace)?;
    let user_content = user_content(&scope, &workspace, ownership.as_ref());
    Ok(RemovalInventory {
        workspace,
        dirty_worktrees,
        user_content,
        name: name.into(),
        metadata: None,
        metadata_bytes: None,
        targets: Vec::new(),
        recovery,
        recovery_bytes,
        orphaned,
        full: Some(Inventory { scope, warnings }),
    })
}

pub(super) fn summary(inventory: &RemovalInventory) -> RemovalSummary {
    let Some(full) = &inventory.full else {
        return RemovalSummary {
            workspace: inventory.workspace.clone(),
            present: inventory.workspace.exists(),
            repositories: Vec::new(),
            dirty_worktrees: inventory.dirty_worktrees.clone(),
            user_content: inventory.user_content.clone(),
            warnings: Vec::new(),
        };
    };
    let workspace = &inventory.workspace;
    RemovalSummary {
        workspace: workspace.clone(),
        present: full.scope.present,
        repositories: full
            .scope
            .repositories
            .iter()
            .map(|repo| RemovalRepositorySummary {
                path: repo.path.clone(),
                kind: if repo.bare {
                    "bare_repository"
                } else if external(repo, workspace) {
                    "linked_worktree"
                } else {
                    "repository"
                },
                source: external(repo, workspace)
                    .then(|| gitops::source_repository_path(&repo.common)),
                branch: repo.branch.clone(),
                base_ref: repo.base_ref.clone(),
                preserve_reason: repo.preserve_reason.clone(),
                dirty: inventory
                    .dirty_worktrees
                    .iter()
                    .any(|path| same_identity_path(path, &repo.path)),
            })
            .collect(),
        dirty_worktrees: inventory.dirty_worktrees.clone(),
        user_content: inventory.user_content.clone(),
        warnings: full.warnings.clone(),
    }
}

pub(super) fn execute(
    service: &WorkspaceService,
    inventory: RemovalInventory,
    force: bool,
    delete_branch: bool,
    delete_remote_branch: bool,
    cleanup: impl FnOnce(&Path) -> Result<Vec<String>, WorkspaceError>,
) -> Result<RemoveOutcome, WorkspaceError> {
    let _phase = service
        .progress
        .phase(format!("Removing workspace {}", inventory.name));
    validate_root(service, &inventory.workspace)?;
    let recovery = find_removal_recovery(&inventory.workspace)?;
    let recovery_bytes = recovery
        .as_ref()
        .map(|journal| fs::read(journal.staging.join("recovery.json")))
        .transpose()?;
    if service.workspace_path(&inventory.name)? != inventory.workspace
        || recovery_bytes != inventory.recovery_bytes
    {
        return Err(WorkspaceError::RemovalChanged {
            path: inventory.workspace.clone(),
            reason: "workspace selection or recovery state changed".into(),
        });
    }
    if !force {
        if let Some(path) = inventory.dirty_worktrees.first() {
            return Err(gitops::GitError::Dirty(path.clone()).into());
        }
        if let Some(path) = inventory.user_content.first() {
            return Err(WorkspaceError::RemovalBlocked {
                path: path.clone(),
                reason: "workspace contains user or unverified content".into(),
                remediation: "review the removal plan and pass --force to discard it".into(),
            });
        }
    }
    if let Some(mut journal) = inventory.recovery {
        journal.progress = service.progress.clone();
        let _recovering = service
            .progress
            .phase("Resuming interrupted workspace removal");
        if !journal.removal_committing {
            rollback(&mut journal)?;
            return Err(WorkspaceError::PartialCleanup(
                "interrupted staging restored; rerun removal to inspect the restored contents"
                    .into(),
            ));
        }
        let warnings = {
            let _settings = service
                .progress
                .phase("Updating external integration settings");
            cleanup(&inventory.workspace)?
        };
        return finish(&mut journal, warnings, !force);
    }
    let full = inventory.full.unwrap();
    let scope = full.scope;
    let workspace = inventory.workspace;
    if !scope.present && legacy_workspace_locks(&workspace)?.0.is_empty() {
        let mut warnings = full.warnings;
        {
            let _settings = service
                .progress
                .phase("Updating external integration settings");
            warnings.extend(cleanup(&workspace)?);
        }
        warnings.extend(legacy_workspace_locks(&workspace)?.1);
        let mut outcome = service.prune_orphaned_worktrees(&inventory.orphaned, delete_branch)?;
        outcome.warnings.extend(warnings);
        return Ok(outcome);
    }
    let mut journal = LifecycleJournal::new(&workspace, "removing");
    journal.progress = service.progress.clone();
    journal.removal_scope = Some(scope.clone());
    journal.removal_delete_branch = delete_branch;
    journal.removal_delete_remote_branch = delete_remote_branch;
    journal.record_recovery()?;
    let mut warnings = full.warnings;
    let mut orphaned = RemoveOutcome::default();
    let result = (|| {
        {
            let _settings = service
                .progress
                .phase("Updating external integration settings");
            warnings.extend(cleanup(&workspace)?);
        }
        orphaned = service.prune_orphaned_worktrees(&inventory.orphaned, delete_branch)?;
        validate_root(service, &workspace)?;
        let _staging = service
            .progress
            .phase("Staging workspace contents for recovery");
        let mut repos: Vec<_> = scope
            .repositories
            .iter()
            .filter(|repo| external(repo, &workspace))
            .collect();
        repos.sort_by_key(|repo| std::cmp::Reverse(repo.path.components().count()));
        for (index, repo) in repos.into_iter().enumerate() {
            reject_parent_redirects(&repo.path, &workspace)?;
            paths::reject_redirect(&repo.path)?;
            journal.stage_worktree(&repo.path, &format!("full-worktree-{index}"))?;
        }
        if workspace.exists() {
            for entry in fs::read_dir(&workspace)?.collect::<Result<Vec<_>, _>>()? {
                journal.stage_path(
                    &entry.path(),
                    &format!("full-files-{}", journal.moved.len()),
                )?;
            }
        }
        let (locks, lock_warnings) = legacy_workspace_locks(&workspace)?;
        warnings.extend(lock_warnings);
        for path in locks {
            journal.stage_path(&path, "legacy-locks")?;
        }
        journal.removal_committing = true;
        journal.record_recovery()?;
        validate(&journal)?;
        Ok::<(), WorkspaceError>(())
    })();
    if let Err(error) = result {
        if let Err(rollback) = rollback(&mut journal) {
            return Err(WorkspaceError::PartialCleanup(format!(
                "{error}; {rollback}"
            )));
        }
        return Err(error);
    }
    let mut outcome = finish(&mut journal, warnings, false)?;
    outcome
        .pending_branch_deletions
        .extend(orphaned.pending_branch_deletions);
    outcome.warnings.extend(orphaned.warnings);
    Ok(outcome)
}

fn validate(journal: &LifecycleJournal) -> Result<(), WorkspaceError> {
    let fail = |message: &str| {
        WorkspaceError::PartialCleanup(format!(
            "{message}; recovery retained at {}",
            journal.staging.display()
        ))
    };
    let scope = journal
        .removal_scope
        .as_ref()
        .ok_or_else(|| fail("missing directory inventory"))?;
    paths::reject_redirect(&journal.staging)?;
    paths::reject_redirect(&journal.workspace)?;
    if journal.staging.parent() != journal.workspace.parent()
        || !journal.created_worktrees.is_empty()
        || !journal.created_helpers.is_empty()
        || !journal.created_branches.is_empty()
        || !journal.generated.is_empty()
        || !journal.stale_worktrees.is_empty()
    {
        return Err(fail("invalid removal journal"));
    }
    for entry in &scope.entries {
        if !entry.path.starts_with(&journal.workspace)
            || entry
                .path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(fail("inventory path escapes workspace"));
        }
    }
    for repo in &scope.repositories {
        if !scope
            .entries
            .iter()
            .any(|entry| entry.path == repo.path && entry.directory && !entry.link)
            || repo
                .submodules
                .iter()
                .any(|path| !path.starts_with(&repo.path) || path == &repo.path)
        {
            return Err(fail("invalid repository inventory"));
        }
    }
    let mut staged_seen = std::collections::HashSet::new();
    for (staged, original) in &journal.moved {
        let legacy = legacy_workspace_locks(&journal.workspace)?
            .0
            .contains(original)
            || ["lock", "vscode-settings.lock"].iter().any(|suffix| {
                journal.workspace.parent().unwrap().join(format!(
                    ".{}.{}",
                    journal.workspace.file_name().unwrap().to_string_lossy(),
                    suffix
                )) == *original
            });
        if staged.parent().and_then(Path::parent) != Some(journal.staging.as_path())
            || staged.file_name() != original.file_name()
            || !staged_seen.insert(staged.clone())
            || !(original.parent() == Some(journal.workspace.as_path()) || legacy)
        {
            return Err(fail("invalid staged content path"));
        }
        reject_parent_redirects(staged, &journal.staging)?;
        if legacy {
            match staged.symlink_metadata() {
                Ok(disk) if !disk.is_file() || helpers::is_link(&disk) || disk.len() != 0 => {
                    return Err(fail("legacy sidecar is not an empty regular file"));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        if original.parent() == Some(journal.workspace.as_path()) {
            paths::reject_redirect(&journal.workspace)?;
        }
    }
    for plan in &journal.moved_worktrees {
        if plan.staged.parent().and_then(Path::parent) != Some(journal.staging.as_path())
            || plan.staged.file_name() != plan.original.file_name()
            || !staged_seen.insert(plan.staged.clone())
            || !scope
                .repositories
                .iter()
                .any(|repo| repo.path == plan.original && external(repo, &journal.workspace))
        {
            return Err(fail("invalid staged checkout"));
        }
        reject_parent_redirects(&plan.staged, &journal.staging)?;
        paths::reject_redirect(&plan.staged)?;
        if plan.original != journal.workspace {
            reject_parent_redirects(&plan.original, &journal.workspace)?;
        }
        let repo = scope
            .repositories
            .iter()
            .find(|repo| repo.path == plan.original)
            .unwrap();
        plan.validate_removal_scope(&repo.common, &repo.admin)?;
    }
    if journal.removal_committing
        && journal.workspace.exists()
        && fs::read_dir(&journal.workspace)?.next().is_some()
    {
        return Err(fail("workspace contents reappeared after staging"));
    }
    Ok(())
}

fn relocated(path: &Path, journal: &LifecycleJournal) -> PathBuf {
    if let Some(plan) = journal
        .moved_worktrees
        .iter()
        .filter(|plan| path.starts_with(&plan.original))
        .max_by_key(|plan| plan.original.components().count())
    {
        return plan.staged.join(path.strip_prefix(&plan.original).unwrap());
    }
    if let Some((staged, original)) = journal
        .moved
        .iter()
        .find(|(_, original)| path.starts_with(original))
    {
        return staged.join(path.strip_prefix(original).unwrap());
    }
    path.into()
}

fn staged_dirty(journal: &LifecycleJournal) -> Result<Vec<PathBuf>, WorkspaceError> {
    let mut dirty = Vec::new();
    for repo in &journal.removal_scope.as_ref().unwrap().repositories {
        let path = relocated(&repo.path, journal);
        if path.exists() {
            if journal
                .removal_started_worktrees
                .iter()
                .any(|started| path.starts_with(started))
            {
                dirty.push(path);
            } else if external(repo, &journal.workspace) && path.join(".git").exists() {
                dirty.extend(gitops::dirty_worktree_paths(&path)?);
            } else {
                // Embedded Git administration may have moved with another
                // directory. A retry requires explicit consent for these
                // remaining contents rather than assuming they are clean.
                dirty.push(path);
            }
        }
    }
    dirty.sort();
    dirty.dedup();
    Ok(dirty)
}

fn clear_staging(journal: &LifecycleJournal) -> Result<(), WorkspaceError> {
    for entry in fs::read_dir(&journal.staging)? {
        let path = entry?.path();
        if path.file_name().is_some_and(|name| name == "recovery.json") {
            continue;
        }
        paths::reject_redirect(&path)?;
        if !helpers::remove_empty_directory(&path)? {
            return Err(WorkspaceError::PartialCleanup(format!(
                "unexpected staging content: {}",
                path.display()
            )));
        }
    }
    fs::remove_file(journal.staging.join("recovery.json"))?;
    if let Err(error) = fs::remove_dir(&journal.staging) {
        journal.record_recovery()?;
        return Err(error.into());
    }
    Ok(())
}

fn rollback(journal: &mut LifecycleJournal) -> Result<(), WorkspaceError> {
    let _phase = journal
        .progress
        .phase("Restoring workspace after incomplete removal");
    let result = (|| {
        if !journal
            .moved_worktrees
            .iter()
            .any(|plan| plan.original == journal.workspace)
        {
            fs::create_dir_all(&journal.workspace)?;
        }
        for (staged, original) in journal.moved.iter().rev() {
            if staged.symlink_metadata().is_ok() {
                if original.symlink_metadata().is_ok() {
                    return Err(io::Error::other(format!(
                        "restore destination exists: {}",
                        original.display()
                    ))
                    .into());
                }
                fs::rename(staged, original)?;
            }
        }
        for plan in journal.moved_worktrees.iter().rev() {
            plan.restore()?;
        }
        clear_staging(journal)
    })();
    result.map_err(|error: WorkspaceError| {
        WorkspaceError::PartialCleanup(format!(
            "{error}; recovery retained at {}",
            journal.staging.display()
        ))
    })
}

fn finish(
    journal: &mut LifecycleJournal,
    warnings: Vec<String>,
    recheck_dirty: bool,
) -> Result<RemoveOutcome, WorkspaceError> {
    let _phase = journal.progress.phase("Finalizing workspace removal");
    let result = (|| {
        validate(journal)?;
        if recheck_dirty {
            for plan in &journal.moved_worktrees {
                let _checking = journal
                    .progress
                    .phase(format!("Checking changes in {}", plan.original.display()));
                if let Some(path) = gitops::dirty_worktree_paths(&plan.staged)?.first() {
                    return Err(gitops::GitError::Dirty(path.clone()).into());
                }
            }
        }
        let scope = journal.removal_scope.as_ref().unwrap().clone();
        for plan in &journal.moved_worktrees {
            let _removing = journal
                .progress
                .phase(format!("Removing worktree {}", plan.original.display()));
            let repo = scope
                .repositories
                .iter()
                .find(|repo| repo.path == plan.original)
                .unwrap();
            if !journal.removal_started_worktrees.contains(&plan.staged) {
                journal.removal_started_worktrees.push(plan.staged.clone());
                journal.record_recovery()?;
            }
            if gitops::has_worktree_registration(&repo.common, &plan.staged)? {
                if plan.staged.join(".git").exists() {
                    let actual = gitops::inspect_removal_repository(&plan.staged)?;
                    if !same_identity_path(&actual.common, &repo.common)
                        || actual.branch != repo.branch
                    {
                        return Err(WorkspaceError::InvalidInput(format!(
                            "staged repository changed: {}",
                            plan.staged.display()
                        )));
                    }
                }
                gitops::remove_verified_checkout(
                    &repo.common,
                    &plan.staged,
                    repo.branch.as_deref(),
                )?;
            }
            helpers::remove_path_with_progress(&plan.staged, &journal.progress)?;
        }
        {
            let deleting = journal.progress.entries(format!(
                "Deleting files staged from {}",
                journal.workspace.display()
            ));
            for (staged, _) in &journal.moved {
                if !journal.removal_started_worktrees.contains(staged) {
                    journal.removal_started_worktrees.push(staged.clone());
                    journal.record_recovery()?;
                }
                helpers::remove_path_counted(staged, &deleting)?;
            }
        }
        let mut branch_outcomes = Vec::new();
        for repo in scope
            .repositories
            .iter()
            .filter(|repo| external(repo, &journal.workspace))
        {
            if let Some(branch) = &repo.branch {
                let _branch = journal
                    .progress
                    .phase(format!("Checking branch cleanup for {branch}"));
                let source = gitops::source_repository_path(&repo.common);
                branch_outcomes.push(match &repo.preserve_reason {
                    Some(reason) => gitops::preserved_workspace_branch(
                        &source,
                        branch,
                        repo.base_ref.as_deref(),
                        journal.removal_delete_branch,
                        journal.removal_delete_remote_branch,
                        reason,
                    ),
                    None => gitops::cleanup_workspace_branch(
                        &source,
                        branch,
                        repo.base_ref.as_deref(),
                        journal.removal_delete_branch,
                        journal.removal_delete_remote_branch,
                    ),
                });
            }
        }
        // Never recursively delete the workspace root or newly appeared entries.
        if journal.workspace.exists() && !helpers::remove_empty_directory(&journal.workspace)? {
            return Err(WorkspaceError::PartialCleanup(format!(
                "workspace is not empty: {}",
                journal.workspace.display()
            )));
        }
        clear_staging(journal)?;
        Ok(RemoveOutcome {
            removed: true,
            pending_branch_deletions: Vec::new(),
            branch_outcomes,
            warnings,
        })
    })();
    result.map_err(|error: WorkspaceError| {
        WorkspaceError::PartialCleanup(format!(
            "{error}; retry removal; recovery retained at {}",
            journal.staging.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_staging_is_restored_before_a_fresh_removal() {
        let temp = tempfile::tempdir().unwrap();
        let output = crate::progress::tests::Output::default();
        let progress = crate::progress::Progress::with_writer(Box::new(output.clone()));
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"))
            .with_progress(progress.clone());
        let workspace = service.workspace_path("demo").unwrap();
        fs::create_dir_all(&workspace).unwrap();
        let notes = workspace.join("notes.txt");
        fs::write(&notes, "restore me").unwrap();
        let mut journal = LifecycleJournal::new(&workspace, "removing");
        journal.progress = progress;
        journal.removal_scope = Some(scan(&workspace).unwrap());
        journal.stage_path(&notes, "full-files-0").unwrap();
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(journal.staging.join("recovery.json")).unwrap())
                .unwrap();
        assert!(persisted.get("progress").is_none());
        let error = service.remove("demo", true, false).unwrap_err();
        assert!(error.to_string().contains("staging restored"), "{error}");
        assert_eq!(fs::read_to_string(&notes).unwrap(), "restore me");
        assert!(!journal.staging.exists());
        let stderr = output.text();
        assert!(
            stderr.contains("Resuming interrupted workspace removal"),
            "{stderr}"
        );
        assert!(
            stderr.contains("Restoring workspace after incomplete removal"),
            "{stderr}"
        );
        assert!(!stderr.contains("Finalizing workspace removal"), "{stderr}");
        assert!(service.remove("demo", false, false).is_err());
        assert!(notes.exists());
        service.remove("demo", true, false).unwrap();
        assert!(!workspace.exists());
    }

    #[test]
    fn partially_deleted_embedded_repository_requires_consent_and_can_retry() {
        let temp = tempfile::tempdir().unwrap();
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        let workspace = service.workspace_path("demo").unwrap();
        let clone = workspace.join("clone");
        fs::create_dir_all(&clone).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&clone)
            .status()
            .unwrap()
            .success());
        fs::write(clone.join("data"), "remaining contents").unwrap();
        let mut journal = LifecycleJournal::new(&workspace, "removing");
        journal.removal_scope = Some(scan(&workspace).unwrap());
        journal.stage_path(&clone, "full-files-0").unwrap();
        let staged = journal.moved[0].0.clone();
        journal.removal_started_worktrees.push(staged.clone());
        journal.removal_committing = true;
        journal.record_recovery().unwrap();
        helpers::remove_path(&staged.join(".git")).unwrap();
        assert_eq!(
            service.prepare_removal("demo").unwrap().dirty_worktrees,
            vec![staged.clone()]
        );
        assert!(service.remove("demo", false, false).is_err());
        assert!(staged.join("data").exists());
        service.remove("demo", true, false).unwrap();
        assert!(!workspace.exists());
        assert!(!journal.staging.exists());
    }

    #[cfg(windows)]
    #[test]
    fn final_recovery_directory_failure_recreates_tracking_for_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        let workspace = service.workspace_path("demo").unwrap();
        fs::create_dir_all(&workspace).unwrap();
        let mut journal = LifecycleJournal::new(&workspace, "removing");
        journal.removal_scope = Some(scan(&workspace).unwrap());
        journal.removal_committing = true;
        journal.record_recovery().unwrap();
        let blocker = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(0x02000000)
            .open(&journal.staging)
            .unwrap();
        let error = finish(&mut journal, Vec::new(), false).unwrap_err();
        assert!(error.to_string().contains("recovery retained"), "{error}");
        assert!(!workspace.exists());
        assert!(journal.staging.join("recovery.json").is_file());
        drop(blocker);
        service.remove("demo", false, false).unwrap();
        assert!(!journal.staging.exists());
    }
}
