use loci::{
    model::{HelperMode, WorkspaceMetadata, CURRENT_SCHEMA_VERSION},
    store,
    workspace::{CreateOptions, UpdateOptions, WorkspaceError, WorkspaceService},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

fn repository(root: &Path) -> PathBuf {
    let repo = root.join("app");
    fs::create_dir_all(&repo).unwrap();
    let run = |args: &[&str]| {
        assert!(Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    run(&["init", "-q"]);
    fs::write(repo.join("README"), "test\n").unwrap();
    run(&["add", "."]);
    run(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "initial",
    ]);
    repo
}

fn current_branch(repository: &Path) -> String {
    String::from_utf8(
        Command::new("git")
            .args([
                "-C",
                repository.to_str().unwrap(),
                "branch",
                "--show-current",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned()
}

#[test]
fn lifecycle_uses_git_worktrees_and_metadata() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let metadata = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(metadata.active_repos, vec!["app"]);
    assert!(temp.path().join("work/demo/app/.git").is_file());
    assert_eq!(service.get(Some("demo")).unwrap()[0].name, "demo");
    let written = fs::read_to_string(store::metadata_path(&temp.path().join("work/demo"))).unwrap();
    assert!(written.contains("\"updated_at\": \"20"));
    assert!(written.contains("T"));
    service.remove("demo", true, false).unwrap();
    assert!(!temp.path().join("work/demo").exists());
}

#[test]
fn remove_prunes_stale_worktree_registration_when_workspace_directory_is_already_gone() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = temp.path().join("work/demo");
    assert!(workspace.join("app/.git").is_file());

    // Simulate the workspace folder disappearing without going through
    // `remove` (manual deletion, partial cleanup, crash, etc.), leaving the
    // worktree registered in the source repository but pointing nowhere.
    fs::remove_dir_all(&workspace).unwrap();
    let list = Command::new("git")
        .args(["-C", source.to_str().unwrap(), "worktree", "list"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&list.stdout).contains("demo"));

    let outcome = service.remove("demo", true, true).unwrap();
    assert!(outcome.removed);

    let list = Command::new("git")
        .args(["-C", source.to_str().unwrap(), "worktree", "list"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&list.stdout).contains("demo"));
    // The branch has no configured upstream in this test repository, so
    // deleting it automatically isn't judged safe: it should be reported as
    // a pending deletion rather than removed outright.
    assert_eq!(outcome.pending_branch_deletions.len(), 1);
    assert_eq!(outcome.pending_branch_deletions[0].branch, "demo");
    assert_eq!(outcome.pending_branch_deletions[0].unpushed_commits, None);
    let branches = Command::new("git")
        .args(["-C", source.to_str().unwrap(), "branch"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&branches.stdout).contains("demo"));
}

#[test]
fn remove_deletes_branch_automatically_when_it_has_no_unpushed_commits() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    // Configure a bare "remote" so a pushed worktree branch has a real
    // upstream to compare against.
    let remote = temp.path().join("remote.git");
    assert!(Command::new("git")
        .args(["init", "--bare", "-q", remote.to_str().unwrap()])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "-C",
            source.to_str().unwrap(),
            "remote",
            "add",
            "origin",
            remote.to_str().unwrap(),
        ])
        .status()
        .unwrap()
        .success());

    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = temp.path().join("work/demo");
    let checkout = workspace.join("app");
    assert!(checkout.join(".git").is_file());

    // Push the workspace's branch so it tracks the remote with nothing left
    // ahead of it.
    assert!(Command::new("git")
        .args([
            "-C",
            checkout.to_str().unwrap(),
            "push",
            "-u",
            "origin",
            "demo",
        ])
        .status()
        .unwrap()
        .success());

    fs::remove_dir_all(&workspace).unwrap();

    let outcome = service.remove("demo", true, true).unwrap();
    assert!(outcome.removed);
    assert!(outcome.pending_branch_deletions.is_empty());

    let branches = Command::new("git")
        .args(["-C", source.to_str().unwrap(), "branch"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&branches.stdout).contains("demo"));
}

#[test]
fn full_removal_deletes_only_branches_merged_into_the_recorded_base() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let base = current_branch(&source);
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let metadata = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                base_ref: Some(base.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        metadata.repositories[0].base_ref.as_deref(),
        Some(base.as_str())
    );

    let checkout = temp.path().join("work/demo/app");
    assert!(Command::new("git")
        .args([
            "-C",
            checkout.to_str().unwrap(),
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "workspace work",
        ])
        .status()
        .unwrap()
        .success());

    let outcome = service.remove("demo", false, true).unwrap();
    assert_eq!(outcome.branch_outcomes.len(), 1);
    assert_eq!(outcome.branch_outcomes[0].local.status, "preserved");
    assert!(outcome.branch_outcomes[0]
        .local
        .reason
        .as_deref()
        .unwrap()
        .contains("not merged"));
    assert!(Command::new("git")
        .args([
            "-C",
            source.to_str().unwrap(),
            "show-ref",
            "--verify",
            "--quiet",
            "refs/heads/demo",
        ])
        .status()
        .unwrap()
        .success());
}

#[test]
fn full_removal_deletes_a_squash_merged_branch() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let base = current_branch(&source);
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                base_ref: Some(base),
                ..Default::default()
            },
        )
        .unwrap();
    let git = |repo: &Path, args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let commit = |repo: &Path, message: &str| {
        git(repo, &["add", "."]);
        git(
            repo,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                message,
            ],
        );
    };
    let checkout = temp.path().join("work/demo/app");
    fs::write(checkout.join("feature"), "first change\n").unwrap();
    commit(&checkout, "first feature commit");
    fs::write(checkout.join("feature"), "complete feature\n").unwrap();
    commit(&checkout, "second feature commit");
    git(&source, &["merge", "--squash", "demo"]);
    commit(&source, "squashed feature");

    let outcome = service.remove("demo", false, true).unwrap();
    assert!(outcome.removed);
    assert_eq!(outcome.branch_outcomes[0].local.status, "deleted");
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    assert!(!temp.path().join("work/demo").exists());
}

#[test]
fn full_removal_deletes_merged_branch_when_source_head_is_divergent() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let initial = String::from_utf8(
        Command::new("git")
            .args(["-C", source.to_str().unwrap(), "rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    assert!(Command::new("git")
        .args(["-C", source.to_str().unwrap(), "checkout", "-qb", "base"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "-C",
            source.to_str().unwrap(),
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "base work",
        ])
        .status()
        .unwrap()
        .success());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                base_ref: Some("base".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(Command::new("git")
        .args([
            "-C",
            source.to_str().unwrap(),
            "checkout",
            "-qb",
            "divergent",
            &initial,
        ])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "-C",
            source.to_str().unwrap(),
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "divergent work",
        ])
        .status()
        .unwrap()
        .success());

    let outcome = service.remove("demo", false, true).unwrap();
    assert_eq!(outcome.branch_outcomes[0].local.status, "deleted");
    assert!(!Command::new("git")
        .args([
            "-C",
            source.to_str().unwrap(),
            "show-ref",
            "--verify",
            "--quiet",
            "refs/heads/demo",
        ])
        .status()
        .unwrap()
        .success());
}

#[test]
fn full_removal_preserves_branch_when_metadata_does_not_record_its_base() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    fs::remove_file(store::metadata_path(&temp.path().join("work/demo"))).unwrap();

    let outcome = service.remove("demo", true, true).unwrap();
    assert_eq!(outcome.branch_outcomes.len(), 1);
    assert_eq!(outcome.branch_outcomes[0].local.status, "preserved");
    assert!(outcome.branch_outcomes[0]
        .local
        .reason
        .as_deref()
        .unwrap()
        .contains("unknown"));
}

#[test]
fn full_removal_can_delete_a_merged_tracked_remote_branch_explicitly() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let base = current_branch(&source);
    let remote = temp.path().join("remote.git");
    assert!(Command::new("git")
        .args(["init", "--bare", "-q", remote.to_str().unwrap()])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "-C",
            source.to_str().unwrap(),
            "remote",
            "add",
            "origin",
            remote.to_str().unwrap(),
        ])
        .status()
        .unwrap()
        .success());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                base_ref: Some(base),
                ..Default::default()
            },
        )
        .unwrap();
    let checkout = temp.path().join("work/demo/app");
    assert!(Command::new("git")
        .args([
            "-C",
            checkout.to_str().unwrap(),
            "push",
            "-u",
            "origin",
            "demo",
        ])
        .status()
        .unwrap()
        .success());

    let inventory = service.prepare_removal("demo").unwrap();
    let outcome = service
        .remove_prepared_with_options(inventory, false, true, true, |_| Ok(Vec::new()))
        .unwrap();
    assert_eq!(outcome.branch_outcomes.len(), 1);
    assert_eq!(
        outcome.branch_outcomes[0].local.status, "deleted",
        "{:?}",
        outcome.branch_outcomes[0]
    );
    assert_eq!(
        outcome.branch_outcomes[0].remote.status, "deleted",
        "{:?}",
        outcome.branch_outcomes[0]
    );
    let remote_branch = Command::new("git")
        .args([
            "ls-remote",
            "--heads",
            remote.to_str().unwrap(),
            "refs/heads/demo",
        ])
        .output()
        .unwrap();
    assert!(remote_branch.status.success());
    assert!(remote_branch.stdout.is_empty());
}

#[test]
fn full_removal_preserves_unmerged_local_and_remote_branches() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let base = current_branch(&source);
    let remote = temp.path().join("remote.git");
    assert!(Command::new("git")
        .args(["init", "--bare", "-q", remote.to_str().unwrap()])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "-C",
            source.to_str().unwrap(),
            "remote",
            "add",
            "origin",
            remote.to_str().unwrap(),
        ])
        .status()
        .unwrap()
        .success());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                base_ref: Some(base),
                ..Default::default()
            },
        )
        .unwrap();
    let checkout = temp.path().join("work/demo/app");
    assert!(Command::new("git")
        .args([
            "-C",
            checkout.to_str().unwrap(),
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "unmerged",
        ])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "-C",
            checkout.to_str().unwrap(),
            "push",
            "-u",
            "origin",
            "demo",
        ])
        .status()
        .unwrap()
        .success());

    let inventory = service.prepare_removal("demo").unwrap();
    let outcome = service
        .remove_prepared_with_options(inventory, false, true, true, |_| Ok(Vec::new()))
        .unwrap();
    assert_eq!(outcome.branch_outcomes[0].local.status, "preserved");
    assert_eq!(outcome.branch_outcomes[0].remote.status, "preserved");
    let remote_branch = Command::new("git")
        .args([
            "ls-remote",
            "--heads",
            remote.to_str().unwrap(),
            "refs/heads/demo",
        ])
        .output()
        .unwrap();
    assert!(remote_branch.status.success());
    assert!(!remote_branch.stdout.is_empty());
}

#[test]
fn lifecycle_rejects_traversal() {
    let temp = TempDir::new().unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    assert!(matches!(
        service.get(Some("../escape")),
        Err(WorkspaceError::InvalidName)
    ));
}

#[test]
fn lifecycle_reports_missing_active_repository_as_invalid_input() {
    let temp = TempDir::new().unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));

    assert!(matches!(
        service.new_workspace("demo", CreateOptions::default()),
        Err(WorkspaceError::InvalidInput(message))
            if message.starts_with("at least one active repository is required")
                && message.contains("--no-active-repos")
    ));
}

#[test]
fn lifecycle_reports_missing_repository_source_with_path_context() {
    let temp = TempDir::new().unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let missing = temp.path().join("missing");

    assert!(matches!(
        service.new_workspace(
            "demo",
            CreateOptions {
                active_repos: vec![missing.clone()],
                ..Default::default()
            }
        ),
        Err(WorkspaceError::InvalidInput(message))
            if message.starts_with("invalid repository source:")
                && message.contains(&missing.display().to_string())
    ));

    assert!(matches!(
        service.new_workspace(
            "demo",
            CreateOptions {
                no_active_repos: true,
                helper_repos: vec![missing.clone()],
                ..Default::default()
            }
        ),
        Err(WorkspaceError::InvalidInput(message))
            if message.starts_with("invalid repository source:")
                && message.contains(&missing.display().to_string())
    ));
}

#[test]
fn fetching_origin_updates_explicit_base_ref_before_worktree_creation() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let remote = temp.path().join("remote.git");
    let updater = temp.path().join("updater");
    let run = |cwd: &Path, args: &[&str]| {
        assert!(Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    assert!(Command::new("git")
        .args(["init", "--bare", "-q"])
        .arg(&remote)
        .status()
        .unwrap()
        .success());
    run(&source, &["branch", "-M", "main"]);
    run(
        &source,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run(&source, &["push", "-q", "-u", "origin", "main"]);
    assert!(Command::new("git")
        .args([
            "--git-dir",
            remote.to_str().unwrap(),
            "config",
            "safe.bareRepository",
            "all",
        ])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "--git-dir",
            remote.to_str().unwrap(),
            "symbolic-ref",
            "HEAD",
            "refs/heads/main",
        ])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["clone", "-q"])
        .args([remote.to_str().unwrap(), updater.to_str().unwrap()])
        .status()
        .unwrap()
        .success());
    fs::write(updater.join("README"), "updated\n").unwrap();
    run(&updater, &["add", "README"]);
    run(
        &updater,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "updated",
        ],
    );
    run(&updater, &["push", "-q", "origin", "main"]);

    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "fetched",
            CreateOptions {
                active_repos: vec![source.clone()],
                fetch: true,
                base_ref: Some("origin/main".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("work/fetched/app/README"))
            .unwrap()
            .replace("\r\n", "\n"),
        "updated\n"
    );
}

#[test]
fn create_prune_helpers_removes_helpers_not_in_requested_set() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let helper = temp.path().join("docs");
    fs::create_dir_all(&helper).unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                helper_repos: vec![helper],
                helper_mode: HelperMode::Copy,
                ..Default::default()
            },
        )
        .unwrap();

    let metadata = service
        .create(
            "demo",
            CreateOptions {
                prune_helpers: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(metadata.helper_repos.is_empty());
    assert!(!temp.path().join("work/demo/helpers/docs").exists());
}

#[test]
fn full_removal_finds_nested_clones_and_requires_force_for_all_dirty_content() {
    for state in ["tracked", "staged", "untracked", "ignored"] {
        let temp = fixture();
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        let workspace = service.workspace_path("demo").unwrap();
        let nested = repository(&workspace.join("arbitrary").join("deep"));
        if state == "ignored" {
            fs::write(
                nested.join(".git").join("info").join("exclude"),
                "local-only\n",
            )
            .unwrap();
        }
        let path = if matches!(state, "tracked" | "staged") {
            nested.join("README")
        } else {
            nested.join("local-only")
        };
        fs::write(&path, "unsaved work").unwrap();
        if state == "staged" {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&nested)
                .args(["add", "README"])
                .status()
                .unwrap()
                .success());
        }
        fs::write(workspace.join("notes.txt"), "ordinary contents").unwrap();
        let inventory = service.prepare_removal("demo").unwrap();
        assert_eq!(inventory.dirty_worktrees, vec![nested.clone()]);
        assert!(service
            .remove_prepared(inventory, false, false, |_| panic!(
                "must not mutate settings"
            ))
            .is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "unsaved work");
        assert!(workspace.join("notes.txt").exists());
        assert!(service.remove("demo", true, false).unwrap().removed);
        assert!(!workspace.exists());
    }
}

#[test]
fn full_removal_deletes_detached_worktrees_and_preserves_source() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    let checkout = workspace.join("deep").join("detached");
    fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    let output = Command::new("git")
        .arg("-C")
        .arg(&source)
        .args(["worktree", "add", "--detach"])
        .arg(&checkout)
        .arg("HEAD")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(service
        .prepare_removal("demo")
        .unwrap()
        .dirty_worktrees
        .is_empty());
    assert!(service.remove("demo", false, true).unwrap().removed);
    assert!(!workspace.exists());
    assert_eq!(fs::read_to_string(source.join("README")).unwrap(), "test\n");
    assert!(!loci::gitops::has_worktree_registration(&source, &checkout).unwrap());
}

#[test]
fn full_removal_does_not_delete_git_administration_used_outside_workspace() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    let source = repository(&workspace);
    let outside = temp.path().join("external-checkout");
    loci::gitops::add_worktree(&source, &outside, "external", None, false).unwrap();
    let outside_before = fs::read(outside.join("README")).unwrap();
    let error = service.remove("demo", true, false).unwrap_err();
    assert!(error.to_string().contains("external checkout"), "{error}");
    assert!(source.join(".git").is_dir());
    assert_eq!(fs::read(outside.join("README")).unwrap(), outside_before);
    loci::gitops::remove_worktree(&outside, true, false).unwrap();
    assert!(service.remove("demo", false, false).unwrap().removed);
}

#[test]
fn full_removal_handles_bare_repositories_and_refuses_broken_git_markers() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    let bare = workspace.join("archive.git");
    fs::create_dir_all(&workspace).unwrap();
    assert!(Command::new("git")
        .args(["init", "--bare", "-q"])
        .arg(&bare)
        .status()
        .unwrap()
        .success());
    assert!(service.remove("demo", false, false).unwrap().removed);
    fs::create_dir_all(workspace.join("broken")).unwrap();
    fs::write(workspace.join("broken").join(".git"), "not a Git marker").unwrap();
    for force in [false, true] {
        assert!(service.remove("demo", force, false).is_err());
        assert_eq!(
            fs::read_to_string(workspace.join("broken").join(".git")).unwrap(),
            "not a Git marker"
        );
    }
}

#[test]
fn full_removal_never_follows_links_to_external_dirty_repositories() {
    let temp = fixture();
    let source = repository(temp.path());
    fs::write(source.join("README"), "external dirty data").unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    directory_link(&source, &workspace.join(".vscode"));
    directory_link(&source, &workspace.join("deep").join("linked"));
    assert!(service
        .prepare_removal("demo")
        .unwrap()
        .dirty_worktrees
        .is_empty());
    service.remove("demo", true, false).unwrap();
    assert!(!workspace.exists());
    assert_eq!(
        fs::read_to_string(source.join("README")).unwrap(),
        "external dirty data"
    );
}

#[test]
fn remove_deletes_empty_unrecorded_directory() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("work/test1");
    fs::create_dir_all(&workspace).unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));

    assert!(service.remove("test1", false, false).unwrap().removed);
    assert!(!workspace.exists());
}

#[test]
fn metadata_round_trips_shared_contract_and_unknown_properties() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("demo");
    let metadata = WorkspaceMetadata {
        schema_version: CURRENT_SCHEMA_VERSION,
        name: "demo".into(),
        path: workspace.to_string_lossy().into(),
        branch: "main".into(),
        active_repos: vec!["app".into()],
        helper_mode: HelperMode::Copy,
        unknown_fields: serde_json::Map::from_iter([(
            "FutureSetting".into(),
            serde_json::json!({"enabled": true}),
        )]),
        ..Default::default()
    };

    store::write(&workspace, &metadata).unwrap();
    let raw = fs::read_to_string(store::metadata_path(&workspace)).unwrap();
    assert!(raw.contains("\"schema_version\""));
    assert!(!raw.contains("\"SchemaVersion\""));
    let loaded = store::read(&workspace).unwrap();
    assert_eq!(loaded.helper_mode, HelperMode::Copy);
    assert_eq!(loaded.unknown_fields["FutureSetting"]["enabled"], true);
}

#[test]
fn metadata_accepts_compatible_schema_versions() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("demo");
    let metadata_path = store::metadata_path(&workspace);
    fs::create_dir_all(metadata_path.parent().unwrap()).unwrap();
    for version in [8, 10] {
        fs::write(
            &metadata_path,
            format!(
                r#"{{"schema_version":{version},"name":"demo","path":"C:/work/demo","branch":"demo","active_repos":[],"helper_repos":[]}}"#
            ),
        )
        .unwrap();
        let metadata = store::read(&workspace).unwrap();
        assert_eq!(metadata.schema_version, version.max(CURRENT_SCHEMA_VERSION));
    }
}

#[test]
fn update_preserves_unknown_metadata_properties() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = temp.path().join("work/demo");
    let mut metadata = store::read(&workspace).unwrap();
    metadata.schema_version = CURRENT_SCHEMA_VERSION + 1;
    metadata.min_reader_version = Some(CURRENT_SCHEMA_VERSION);
    metadata
        .unknown_fields
        .insert("FutureSetting".into(), serde_json::json!({"enabled": true}));
    store::write(&workspace, &metadata).unwrap();
    metadata.repositories[0]
        .unknown_fields
        .insert("future_repository_option".into(), serde_json::json!([1, 2]));
    store::write(&workspace, &metadata).unwrap();
    service.update("demo", Default::default()).unwrap();
    let updated = store::read(&workspace).unwrap();
    assert_eq!(updated.schema_version, CURRENT_SCHEMA_VERSION + 1);
    assert_eq!(updated.min_reader_version, Some(CURRENT_SCHEMA_VERSION));
    assert_eq!(
        updated.repositories[0].unknown_fields["future_repository_option"],
        serde_json::json!([1, 2])
    );
    assert_eq!(
        store::read(&workspace).unwrap().unknown_fields["FutureSetting"]["enabled"],
        true
    );
    service.create("demo", CreateOptions::default()).unwrap();
    let recreated = store::read(&workspace).unwrap();
    assert_eq!(recreated.schema_version, CURRENT_SCHEMA_VERSION + 1);
    assert_eq!(recreated.min_reader_version, Some(CURRENT_SCHEMA_VERSION));
    assert_eq!(recreated.unknown_fields["FutureSetting"]["enabled"], true);
    assert_eq!(
        recreated.repositories[0].unknown_fields["future_repository_option"],
        serde_json::json!([1, 2])
    );
}

#[test]
fn legacy_worktree_metadata_updates_without_recreation_or_session_loss() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let created = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                persist_agent_session: true,
                agent: Some("copilot".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let path = store::metadata_path(&workspace);
    let original = serde_json::json!({
        "SchemaVersion": 8,
        "Name": "demo",
        "Path": created.path,
        "Branch": created.branch,
        "ActiveRepos": created.active_repos,
        "HelperRepos": [],
        "PersistAgentSession": true,
        "Agent": "copilot",
        "AgentSessionId": created.agent_session_id,
        "AgentSessionName": created.agent_session_name,
        "LaunchCommand": created.launch_command,
        "EffectiveLaunchCommand": created.effective_launch_command,
        "FutureSetting": {"Name": "unchanged"}
    });
    let bytes = serde_json::to_vec(&original).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        service.get(Some("demo")).unwrap()[0].schema_version,
        CURRENT_SCHEMA_VERSION
    );
    assert_eq!(service.get(None).unwrap().len(), 1);
    service.inspect_for_open("demo").unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let updated = service.update("demo", UpdateOptions::default()).unwrap();
    assert_eq!(updated.agent_session_id, created.agent_session_id);
    assert_eq!(updated.agent_session_name, created.agent_session_name);
    assert_eq!(updated.launch_command, created.launch_command);
    assert_eq!(
        updated.effective_launch_command,
        created.effective_launch_command
    );
    assert_eq!(
        updated.unknown_fields["FutureSetting"],
        original["FutureSetting"]
    );
    assert_eq!(updated.repositories.len(), 1);
    assert!(loci::gitops::is_expected_worktree(
        &source,
        &workspace.join("app"),
        "demo"
    ));
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["schema_version"], CURRENT_SCHEMA_VERSION);
    assert!(saved.get("SchemaVersion").is_none());
    assert_eq!(store::read(&workspace).unwrap(), updated);
}

#[test]
fn list_only_v9_metadata_recovers_verified_ownership_when_adding_a_helper() {
    let temp = fixture();
    let source = repository(temp.path());
    let helper = temp.path().join("docs");
    let added = temp.path().join("extra");
    fs::create_dir_all(&helper).unwrap();
    fs::create_dir_all(&added).unwrap();
    fs::write(helper.join("README"), "retained").unwrap();
    fs::write(added.join("README"), "added").unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let mut metadata = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                helper_repos: vec![helper.clone()],
                persist_agent_session: true,
                agent: Some("copilot".into()),
                neovim: true,
                ..Default::default()
            },
        )
        .unwrap();
    metadata.repositories.clear();
    metadata.generated_files.clear();
    metadata.neovim_layout_script = Some(String::new());
    metadata.resume_command_template = Some(String::new());
    metadata.start_command_template = Some(String::new());
    let workspace = service.workspace_path("demo").unwrap();
    store::write(&workspace, &metadata).unwrap();
    let before = fs::read(store::metadata_path(&workspace)).unwrap();
    service.inspect_for_open("demo").unwrap();
    assert_eq!(fs::read(store::metadata_path(&workspace)).unwrap(), before);
    let updated = service
        .update(
            "demo",
            UpdateOptions {
                add_helper_repos: vec![added.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(updated.repositories.len(), 3);
    assert_eq!(updated.agent_session_id, metadata.agent_session_id);
    assert_eq!(updated.agent_session_name, metadata.agent_session_name);
    assert_eq!(updated.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(updated.helper_repos, ["docs", "extra"]);
    assert_eq!(
        fs::read(workspace.join("helpers").join("docs").join("README")).unwrap(),
        b"retained"
    );
    assert_eq!(
        fs::read(workspace.join("helpers").join("extra").join("README")).unwrap(),
        b"added"
    );
    assert!(loci::gitops::is_expected_worktree(
        &source,
        &workspace.join("app"),
        "demo"
    ));
    assert_eq!(store::read(&workspace).unwrap(), updated);

    let identity = updated
        .repositories
        .iter()
        .find(|item| item.name == "extra")
        .unwrap();
    assert!(loci::paths::same_identity(Path::new(&identity.source), &added).unwrap());
}

#[test]
fn missing_legacy_and_recorded_paths_report_the_failing_path_without_mutation() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let mut metadata = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let path = store::metadata_path(&workspace);
    let missing = temp.path().join("missing-source");
    metadata.repositories[0].source = missing.to_string_lossy().into_owned();
    store::write(&workspace, &metadata).unwrap();
    let before = fs::read(&path).unwrap();
    let error = service
        .update("demo", UpdateOptions::default())
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains(&missing.to_string_lossy().to_string()),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), before);

    metadata.repositories.clear();
    metadata.generated_files.clear();
    metadata.active_repos.clear();
    metadata.helper_repos = vec!["missing-helper".into()];
    store::write(&workspace, &metadata).unwrap();
    let before = fs::read(&path).unwrap();
    let error = service
        .update("demo", UpdateOptions::default())
        .unwrap_err();
    assert!(error.to_string().contains("missing-helper"), "{error}");
    assert!(
        error.to_string().contains("inspect legacy helper"),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn list_only_future_metadata_does_not_authorize_ownership_recovery() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let mut metadata = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    metadata.schema_version = CURRENT_SCHEMA_VERSION + 1;
    metadata.repositories.clear();
    metadata.generated_files.clear();
    let workspace = service.workspace_path("demo").unwrap();
    store::write(&workspace, &metadata).unwrap();
    let path = store::metadata_path(&workspace);
    let before = fs::read(&path).unwrap();
    let error = service
        .update("demo", UpdateOptions::default())
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("no recorded repository ownership identity"));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn legacy_helper_links_migrate_but_unprovable_copies_are_preserved() {
    for mode in [HelperMode::Junction, HelperMode::Copy] {
        let temp = fixture();
        let helper = temp.path().join("docs");
        fs::create_dir_all(&helper).unwrap();
        fs::write(helper.join("README"), "helper content").unwrap();
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        let created = service
            .create(
                "demo",
                CreateOptions {
                    no_active_repos: true,
                    helper_repos: vec![helper.clone()],
                    helper_mode: mode,
                    ..Default::default()
                },
            )
            .unwrap();
        let workspace = service.workspace_path("demo").unwrap();
        let path = store::metadata_path(&workspace);
        let legacy = serde_json::json!({
            "schema_version": 9,
            "name": "demo",
            "path": created.path,
            "branch": "demo",
            "active_repos": [],
            "helper_repos": ["docs"],
            "helper_mode": mode,
            "repositories": [],
            "generated_files": {}
        });
        let bytes = serde_json::to_vec(&legacy).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(service.get(Some("demo")).unwrap()[0].helper_mode, mode);
        let result = service.update("demo", UpdateOptions::default());
        if mode == HelperMode::Copy {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("original source of legacy helper copy"));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        } else {
            let updated = result.unwrap();
            assert_eq!(updated.repositories.len(), 1);
            assert_eq!(updated.repositories[0].helper_mode, Some(mode));
            assert!(loci::paths::same_identity(
                Path::new(&updated.repositories[0].source),
                &helper
            )
            .unwrap());
        }
        assert_eq!(
            fs::read(workspace.join("helpers").join("docs").join("README")).unwrap(),
            b"helper content"
        );
        assert_eq!(fs::read(helper.join("README")).unwrap(), b"helper content");
    }
}

#[test]
fn update_preserves_contract_valid_session_id_and_persistent_launch_command() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let session_id = "01234567-89ab-cdef-0123-456789abcdef";

    let created = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                launch_command: Some("copilot".into()),
                persist_agent_session: true,
                agent_session_id: Some(session_id.into()),
                ..Default::default()
            },
        )
        .unwrap();
    let updated = service.update("demo", Default::default()).unwrap();

    assert_eq!(created.agent_session_id.as_deref(), Some(session_id));
    assert_eq!(updated.agent_session_id.as_deref(), Some(session_id));
    assert_eq!(
        updated.effective_launch_command,
        created.effective_launch_command
    );
}

#[test]
fn remove_deletes_unrecorded_workspace_files() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = temp.path().join("work/demo");
    fs::write(workspace.join("notes.txt"), "keep me\n").unwrap();
    service.remove("demo", true, false).unwrap();
    assert!(!workspace.exists());
    assert!(!workspace.join("app").exists());
}

#[test]
fn remove_deletes_all_local_vscode_content() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let vscode = temp.path().join("work/demo/.vscode");
    fs::create_dir_all(&vscode).unwrap();
    fs::write(vscode.join("extensions.json"), "keep\n").unwrap();

    service.remove("demo", true, false).unwrap();

    assert!(!vscode.exists());
}

#[test]
fn no_agents_file_preserves_existing_agents_file() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                agents_file: true,
                description: Some("Keep this description.".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let agents = temp.path().join("work/demo/AGENTS.md");
    let original = fs::read_to_string(&agents).unwrap();

    service
        .update(
            "demo",
            loci::workspace::UpdateOptions {
                agents_file: false,
                ..Default::default()
            },
        )
        .unwrap();

    assert_eq!(fs::read_to_string(agents).unwrap(), original);
}

#[test]
fn update_preserves_existing_agents_description() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                agents_file: true,
                description: Some("Keep this description.".into()),
                ..Default::default()
            },
        )
        .unwrap();

    service
        .update(
            "demo",
            loci::workspace::UpdateOptions {
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();

    let content = fs::read_to_string(temp.path().join("work/demo/AGENTS.md")).unwrap();
    assert!(content.starts_with("# Agent workspace: demo\n\nKeep this description.\n\n"));
}

#[test]
fn repeated_active_addition_is_idempotent() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let metadata = service
        .update(
            "demo",
            loci::workspace::UpdateOptions {
                add_active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(metadata.active_repos, vec!["app"]);
}

#[test]
fn unmanaged_helper_addition_is_rejected() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let helper = temp.path().join("docs");
    fs::create_dir_all(&helper).unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let destination = temp.path().join("work/demo/helpers/docs");
    fs::create_dir_all(&destination).unwrap();

    assert!(matches!(
        service.update(
            "demo",
            loci::workspace::UpdateOptions {
                add_helper_repos: vec![helper],
                ..Default::default()
            },
        ),
        Err(WorkspaceError::Unmanaged(path)) if path.ends_with("helpers\\docs") || path.ends_with("helpers/docs")
    ));
}

#[test]
fn update_preserves_unowned_generated_file_directory_with_warning() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = temp.path().join("work/demo");
    fs::create_dir(workspace.join("AGENTS.md")).unwrap();

    let updated = service
        .update(
            "demo",
            loci::workspace::UpdateOptions {
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(updated
        .warnings
        .iter()
        .any(|warning| warning.contains("AGENTS.md")));
    assert!(workspace.join("AGENTS.md").is_dir());
}

fn fixture() -> TempDir {
    tempfile::tempdir_in("target").unwrap()
}

#[test]
fn removal_identifies_unverified_workspace_content_and_requires_consent() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                agents_file: true,
                no_active_repos: true,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let clean = service.prepare_removal("demo").unwrap();
    assert!(clean.user_content.is_empty(), "{:?}", clean.user_content);

    let script = workspace.join("scripts").join("nested").join("deploy.sh");
    let helper = workspace.join("helpers").join("copied").join("notes");
    for path in [&script, &helper] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "user content").unwrap();
    }
    let guidance = workspace.join("AGENTS.md");
    fs::write(&guidance, "edited").unwrap();
    let inventory = service.prepare_removal("demo").unwrap();
    for path in [&script, &helper, &guidance] {
        assert!(
            inventory.user_content.contains(path),
            "{:?}",
            inventory.user_content
        );
    }
    assert!(service.remove("demo", false, false).is_err());
    assert_eq!(fs::read_to_string(&script).unwrap(), "user content");
    assert!(service.remove("demo", true, false).unwrap().removed);
    assert!(!workspace.exists());
}

#[test]
fn removal_cleans_complete_runtime_namespace_without_following_links() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                agents_file: true,
                agent: Some("claude".into()),
                vscode_profile: true,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let runtime = workspace.join(".loci");
    for relative in [
        "session.started.json",
        ".session.started.lock",
        "nvim-layout.vim",
        "launch-terminal.sh",
        "nvim-instances\\instance.json",
        "nvim-instances\\instance.log",
        "nested\\obsolete\\data",
    ] {
        let path = runtime.join(relative.replace('\\', std::path::MAIN_SEPARATOR_STR));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "runtime").unwrap();
    }
    for file in ["AGENTS.md", "CLAUDE.md"] {
        fs::write(workspace.join(file), "edited owned guidance").unwrap();
    }
    fs::write(workspace.join("notes.txt"), "unowned root file").unwrap();
    fs::create_dir_all(workspace.join(".vscode")).unwrap();
    fs::write(workspace.join(".vscode").join("user.json"), "user settings").unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "outside data").unwrap();
    directory_link(&outside, &runtime.join("redirect"));
    let shared_lock = service.work_root.join(".demo.lock");
    fs::write(&shared_lock, "shared lock").unwrap();

    let result = service.remove("demo", true, false).unwrap();
    assert!(result.removed);
    assert!(!runtime.exists());
    assert!(!workspace.join("AGENTS.md").exists());
    assert!(!workspace.join("CLAUDE.md").exists());
    assert!(!workspace.join("app").exists());
    assert_eq!(fs::read_to_string(source.join("README")).unwrap(), "test\n");
    assert_eq!(
        fs::read_to_string(outside.join("keep")).unwrap(),
        "outside data"
    );
    assert_eq!(fs::read_to_string(shared_lock).unwrap(), "shared lock");
    assert!(!workspace.exists());
}

#[test]
fn removal_without_metadata_deletes_clean_clone_and_all_content() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    let runtime = workspace.join(".loci");
    let source = repository(&workspace);
    fs::create_dir_all(workspace.join(".vscode")).unwrap();
    fs::create_dir_all(workspace.join("helpers")).unwrap();
    for file in ["AGENTS.md", "CLAUDE.md", "notes.txt"] {
        fs::write(workspace.join(file), "preserve").unwrap();
    }
    fs::write(workspace.join(".vscode").join("settings.json"), "preserve").unwrap();
    fs::create_dir_all(runtime.join("nvim-instances")).unwrap();
    fs::write(runtime.join("nvim-instances").join("stale.log"), "runtime").unwrap();
    assert!(source.join(".git").is_dir());
    assert!(service.removal_dirty_worktrees("demo").unwrap().is_empty());
    assert!(service.remove("demo", false, false).is_err());
    assert!(service.remove("demo", true, false).unwrap().removed);
    assert!(!workspace.exists());
    assert!(!service.remove("demo", false, false).unwrap().removed);
}

#[test]
fn removal_allows_integration_cleanup_retry_when_only_vscode_remains() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    let settings = workspace.join(".vscode").join("settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, r#"{"user.setting":true}"#).unwrap();
    assert!(service.removal_dirty_worktrees("demo").unwrap().is_empty());
    let outcome = service.remove("demo", true, false).unwrap();
    assert!(outcome.removed);
    assert!(outcome.pending_branch_deletions.is_empty());
    assert!(!settings.exists());
    assert!(!workspace.exists());
}

#[test]
fn removal_cleans_only_empty_workspace_specific_legacy_sidecars_on_retries() {
    for state in 0..4 {
        let temp = fixture();
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        let workspace = service.workspace_path("demo").unwrap();
        if state == 0 {
            service
                .create(
                    "demo",
                    CreateOptions {
                        no_active_repos: true,
                        ..Default::default()
                    },
                )
                .unwrap();
        } else {
            fs::create_dir_all(&service.work_root).unwrap();
            if state == 1 {
                fs::create_dir_all(workspace.join(".loci")).unwrap();
                fs::write(workspace.join(".loci").join("runtime.log"), "log").unwrap();
            } else if state == 2 {
                fs::create_dir_all(workspace.join(".vscode")).unwrap();
                fs::write(workspace.join(".vscode").join("settings.json"), "unowned").unwrap();
            }
        }
        let locks = [
            service.work_root.join(".demo.lock"),
            service.work_root.join(".demo.vscode-settings.lock"),
        ];
        for lock in &locks {
            fs::write(lock, []).unwrap();
        }
        let unrelated = [
            service.work_root.join(".other.lock"),
            service.work_root.join(".windows-terminal-settings.lock"),
        ];
        for lock in &unrelated {
            fs::write(lock, []).unwrap();
        }
        if state == 0 {
            service.update("demo", Default::default()).unwrap();
            for lock in &locks {
                assert!(lock.is_file());
            }
        }
        assert!(service.remove("demo", true, false).unwrap().removed);
        for lock in locks {
            assert!(!lock.exists());
        }
        for lock in unrelated {
            assert!(lock.is_file());
        }
        assert!(!service.remove("demo", true, false).unwrap().removed);
        assert!(!workspace.exists());
    }
}

#[test]
fn removal_preserves_and_reports_nonempty_and_redirected_legacy_sidecars() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    fs::create_dir_all(&service.work_root).unwrap();
    let nonempty = service.work_root.join(".demo.lock");
    fs::write(&nonempty, "unowned lock data").unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "preserve").unwrap();
    let redirected = service.work_root.join(".demo.vscode-settings.lock");
    directory_link(&outside, &redirected);
    let outcome = service.remove("demo", true, false).unwrap();
    assert!(!outcome.removed);
    assert_eq!(outcome.warnings.len(), 2);
    assert_eq!(fs::read_to_string(nonempty).unwrap(), "unowned lock data");
    assert!(loci::helpers::is_link(
        &redirected.symlink_metadata().unwrap()
    ));
    assert_eq!(
        fs::read_to_string(outside.join("keep")).unwrap(),
        "preserve"
    );
}

#[test]
fn removal_unlinks_redirected_residual_namespace_without_touching_target() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "preserve").unwrap();
    directory_link(&outside, &workspace.join(".loci"));
    assert!(service.removal_dirty_worktrees("demo").unwrap().is_empty());
    assert!(service
        .prepare_removal("demo")
        .unwrap()
        .user_content
        .contains(&workspace.join(".loci")));
    assert!(service.remove("demo", false, false).is_err());
    assert!(service.remove("demo", true, false).unwrap().removed);
    assert!(!workspace.exists());
    assert_eq!(
        fs::read_to_string(outside.join("keep")).unwrap(),
        "preserve"
    );
}

#[test]
fn removal_dirty_preflight_reports_owned_worktrees_and_force_is_required() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    assert!(service
        .removal_dirty_worktrees("missing")
        .unwrap()
        .is_empty());
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let checkout = workspace.join("app");
    assert!(service.removal_dirty_worktrees("demo").unwrap().is_empty());
    fs::write(checkout.join("README"), "dirty tracked data").unwrap();
    fs::write(checkout.join("untracked"), "dirty untracked data").unwrap();
    assert_eq!(
        service.removal_dirty_worktrees("demo").unwrap(),
        std::slice::from_ref(&checkout)
    );
    assert!(service.remove("demo", false, false).is_err());
    assert_eq!(
        fs::read_to_string(checkout.join("README")).unwrap(),
        "dirty tracked data"
    );
    assert!(store::metadata_path(&workspace).is_file());
    service.remove("demo", true, false).unwrap();
    assert!(!workspace.exists());
    assert_eq!(fs::read_to_string(source.join("README")).unwrap(), "test\n");
}

#[test]
fn removal_ignores_invalid_metadata_and_uses_actual_repository_identity() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let original = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    for invalid in 0..3 {
        let mut metadata = original.clone();
        match invalid {
            0 => metadata.name = "other".into(),
            1 => metadata.path = temp.path().join("other").to_string_lossy().into_owned(),
            _ => metadata.repositories[0].destination = metadata.repositories[0].source.clone(),
        }
        store::write(&workspace, &metadata).unwrap();
        let bytes = fs::read(store::metadata_path(&workspace)).unwrap();
        assert!(service.removal_dirty_worktrees("demo").unwrap().is_empty());
        assert_eq!(fs::read(store::metadata_path(&workspace)).unwrap(), bytes);
        assert!(workspace.join("app").join(".git").is_file());
    }
    fs::write(store::metadata_path(&workspace), "{malformed").unwrap();
    assert!(service.removal_dirty_worktrees("demo").unwrap().is_empty());
    assert!(service
        .prepare_removal("demo")
        .unwrap()
        .user_content
        .contains(&store::metadata_path(&workspace)));
    assert!(service.remove("demo", false, false).is_err());
    assert_eq!(
        fs::read_to_string(store::metadata_path(&workspace)).unwrap(),
        "{malformed"
    );
    service.remove("demo", true, false).unwrap();
    assert!(!workspace.exists());
}

#[cfg(windows)]
#[test]
fn removal_staging_failure_restores_complete_runtime_namespace() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                no_active_repos: true,
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let runtime = workspace.join(".loci");
    fs::create_dir_all(runtime.join("nvim-instances")).unwrap();
    let log = runtime.join("nvim-instances").join("instance.log");
    fs::write(&log, "recover runtime").unwrap();
    let legacy_lock = service.work_root.join(".demo.lock");
    fs::write(&legacy_lock, []).unwrap();
    let original = fs::read(store::metadata_path(&workspace)).unwrap();
    let blocker = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(workspace.join("AGENTS.md"))
        .unwrap();
    assert!(service.remove("demo", true, false).is_err());
    assert_eq!(fs::read_to_string(&log).unwrap(), "recover runtime");
    assert_eq!(
        fs::read(store::metadata_path(&workspace)).unwrap(),
        original
    );
    assert!(legacy_lock.is_file());
    assert_eq!(fs::read_dir(&service.work_root).unwrap().count(), 2);
    drop(blocker);
    service.remove("demo", true, false).unwrap();
    assert!(!workspace.exists());
    assert!(!legacy_lock.exists());
}

#[test]
fn portable_guidance_purpose_survives_repeated_create_update_and_repository_addition() {
    use loci::{model::WorkspacePurpose, workspace::UpdateOptions};
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let metadata = service
        .create(
            "control",
            CreateOptions {
                purpose: Some(WorkspacePurpose::Orchestrator),
                allow_empty_active_repos: true,
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(metadata.purpose, Some(WorkspacePurpose::Orchestrator));
    assert!(metadata.active_repos.is_empty());
    let source = repository(temp.path());
    let metadata = service
        .update(
            "control",
            UpdateOptions {
                add_active_repos: vec![source],
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(metadata.purpose, Some(WorkspacePurpose::Orchestrator));
    let metadata = service
        .create(
            "control",
            CreateOptions {
                allow_empty_active_repos: true,
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(metadata.purpose, Some(WorkspacePurpose::Orchestrator));
    assert_eq!(metadata.active_repos, ["app"]);
    let workspace = service.workspace_path("control").unwrap();
    let saved = fs::read_to_string(store::metadata_path(&workspace)).unwrap();
    assert!(saved.contains("\"purpose\": \"orchestrator\""));
    assert!(!saved.contains("preset"));
    assert!(fs::read_to_string(workspace.join("AGENTS.md"))
        .unwrap()
        .contains("Orchestrator purpose"));
    assert_eq!(
        service.get(Some("control")).unwrap()[0].purpose,
        metadata.purpose
    );
    service.remove("control", true, false).unwrap();
    assert!(!workspace.exists());
}

#[test]
fn portable_guidance_claude_adapter_is_owned_and_agent_switch_removes_it() {
    use loci::workspace::UpdateOptions;
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let metadata = service
        .create(
            "control",
            CreateOptions {
                no_active_repos: true,
                agent: Some("claude".into()),
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(metadata.purpose, None);
    assert!(metadata.generated_files.contains_key("CLAUDE.md"));
    let workspace = service.workspace_path("control").unwrap();
    assert_eq!(
        fs::read_to_string(workspace.join("CLAUDE.md")).unwrap(),
        "@AGENTS.md\n"
    );
    assert!(!fs::read_to_string(workspace.join("AGENTS.md"))
        .unwrap()
        .contains("Orchestrator purpose"));
    let metadata = service
        .update(
            "control",
            UpdateOptions {
                agent: Some("codex".into()),
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!workspace.join("CLAUDE.md").exists());
    assert!(!metadata.generated_files.contains_key("CLAUDE.md"));
    service
        .update(
            "control",
            UpdateOptions {
                agent: Some("claude".into()),
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    service.remove("control", true, false).unwrap();
    assert!(!workspace.exists());
}

#[test]
fn portable_guidance_no_agents_file_suppresses_creation_and_preserves_existing_content() {
    use loci::{model::WorkspacePurpose, workspace::UpdateOptions};
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let metadata = service
        .create(
            "control",
            CreateOptions {
                no_active_repos: true,
                purpose: Some(WorkspacePurpose::Orchestrator),
                agent: Some("claude".into()),
                agents_file: false,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("control").unwrap();
    assert!(metadata.generated_files.is_empty());
    assert!(!workspace.join("AGENTS.md").exists());
    assert!(!workspace.join("CLAUDE.md").exists());
    for file in ["AGENTS.md", "CLAUDE.md"] {
        fs::write(workspace.join(file), "user instructions\n").unwrap();
    }
    service.update("control", UpdateOptions::default()).unwrap();
    service.remove("control", true, false).unwrap();
    assert!(!workspace.exists());
}

#[test]
fn portable_guidance_preserves_edits_on_update_but_removes_all_adapters() {
    use loci::workspace::UpdateOptions;
    for owned in [false, true] {
        let temp = fixture();
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        service
            .create(
                "control",
                CreateOptions {
                    no_active_repos: true,
                    agent: Some("claude".into()),
                    agents_file: owned,
                    ..Default::default()
                },
            )
            .unwrap();
        let workspace = service.workspace_path("control").unwrap();
        for file in ["AGENTS.md", "CLAUDE.md"] {
            fs::write(workspace.join(file), "user instructions\n").unwrap();
        }
        let metadata = service
            .create(
                "control",
                CreateOptions {
                    agent: Some("claude".into()),
                    agents_file: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(metadata
            .warnings
            .iter()
            .any(|warning| warning.contains("add @AGENTS.md")));
        let metadata = service
            .update(
                "control",
                UpdateOptions {
                    agent: Some("copilot".into()),
                    agents_file: true,
                    ..Default::default()
                },
            )
            .unwrap();
        if owned {
            assert!(metadata
                .warnings
                .iter()
                .any(|warning| warning.contains("remove it manually")));
        }
        for file in ["AGENTS.md", "CLAUDE.md"] {
            assert_eq!(
                fs::read_to_string(workspace.join(file)).unwrap(),
                "user instructions\n"
            );
        }
        service.remove("control", true, false).unwrap();
        assert!(!workspace.exists());
    }
}

#[test]
fn portable_guidance_does_not_import_a_directory_as_agents_file() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "control",
            CreateOptions {
                no_active_repos: true,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("control").unwrap();
    fs::create_dir(workspace.join("AGENTS.md")).unwrap();
    let metadata = service
        .update(
            "control",
            loci::workspace::UpdateOptions {
                agent: Some("claude".into()),
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(workspace.join("AGENTS.md").is_dir());
    assert!(!workspace.join("CLAUDE.md").exists());
    assert!(metadata
        .warnings
        .iter()
        .any(|warning| warning.contains("regular, non-redirected AGENTS.md")));
}

#[test]
fn portable_guidance_adapter_imports_preserved_user_guidance() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "control",
            CreateOptions {
                no_active_repos: true,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("control").unwrap();
    fs::write(workspace.join("AGENTS.md"), "user guidance\n").unwrap();
    let metadata = service
        .update(
            "control",
            loci::workspace::UpdateOptions {
                agent: Some("claude".into()),
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!metadata.generated_files.contains_key("AGENTS.md"));
    assert!(metadata.generated_files.contains_key("CLAUDE.md"));
    assert_eq!(
        fs::read_to_string(workspace.join("AGENTS.md")).unwrap(),
        "user guidance\n"
    );
    assert_eq!(
        fs::read_to_string(workspace.join("CLAUDE.md")).unwrap(),
        "@AGENTS.md\n"
    );
    service.remove("control", true, false).unwrap();
    assert!(!workspace.join("AGENTS.md").exists());
    assert!(!workspace.join("CLAUDE.md").exists());
}

#[cfg(windows)]
#[test]
fn portable_guidance_rollback_restores_owned_adapters_and_preserves_edits() {
    use loci::workspace::UpdateOptions;
    use std::os::windows::fs::OpenOptionsExt;
    for initial_agent in ["copilot", "claude"] {
        for edited in [false, true] {
            let temp = fixture();
            let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
            service
                .create(
                    "control",
                    CreateOptions {
                        no_active_repos: true,
                        agent: Some(initial_agent.into()),
                        agents_file: true,
                        ..Default::default()
                    },
                )
                .unwrap();
            let workspace = service.workspace_path("control").unwrap();
            if edited {
                fs::write(workspace.join("AGENTS.md"), "user guidance\n").unwrap();
                fs::write(workspace.join("CLAUDE.md"), "user adapter\n").unwrap();
            }
            let metadata_path = store::metadata_path(&workspace);
            let before_metadata = fs::read(&metadata_path).unwrap();
            let before_agents = fs::read(workspace.join("AGENTS.md")).unwrap();
            let before_adapter = fs::read(workspace.join("CLAUDE.md")).ok();
            let blocker = fs::OpenOptions::new()
                .read(true)
                .share_mode(3)
                .open(&metadata_path)
                .unwrap();
            let result = service.update(
                "control",
                UpdateOptions {
                    agent: Some(
                        if initial_agent == "claude" {
                            "copilot"
                        } else {
                            "claude"
                        }
                        .into(),
                    ),
                    agents_file: true,
                    description: Some("Changed".into()),
                    ..Default::default()
                },
            );
            assert!(result.is_err());
            assert_eq!(fs::read(&metadata_path).unwrap(), before_metadata);
            assert_eq!(
                fs::read(workspace.join("AGENTS.md")).unwrap(),
                before_agents
            );
            assert_eq!(fs::read(workspace.join("CLAUDE.md")).ok(), before_adapter);
            let result = service.create(
                "control",
                CreateOptions {
                    purpose: Some(loci::model::WorkspacePurpose::Orchestrator),
                    agent: Some(
                        if initial_agent == "claude" {
                            "copilot"
                        } else {
                            "claude"
                        }
                        .into(),
                    ),
                    agents_file: true,
                    description: Some("Changed".into()),
                    ..Default::default()
                },
            );
            assert!(result.is_err());
            assert_eq!(fs::read(&metadata_path).unwrap(), before_metadata);
            assert_eq!(
                fs::read(workspace.join("AGENTS.md")).unwrap(),
                before_agents
            );
            assert_eq!(fs::read(workspace.join("CLAUDE.md")).ok(), before_adapter);
            drop(blocker);
            service.remove("control", true, false).unwrap();
        }
    }
}

#[test]
fn manual_worktree_is_not_adopted_by_update_but_is_removed() {
    let temp = fixture();
    let source = repository(temp.path());
    let extra = repository(&temp.path().join("other"));
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let manual = workspace.join("manual");
    loci::gitops::add_worktree(&extra, &manual, "manual", None, false).unwrap();
    let before = fs::read(store::metadata_path(&workspace)).unwrap();
    assert!(service.update("demo", Default::default()).is_err());
    assert_eq!(fs::read(store::metadata_path(&workspace)).unwrap(), before);
    assert!(service
        .prepare_removal("demo")
        .unwrap()
        .dirty_worktrees
        .is_empty());
    service.remove("demo", false, false).unwrap();
    assert!(!workspace.exists());
    assert!(!loci::gitops::has_worktree_registration(&extra, &manual).unwrap());
}

#[test]
fn existing_expected_but_unrecorded_worktree_cannot_be_adopted() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    fs::create_dir_all(&workspace).unwrap();
    loci::gitops::add_worktree(&source, &workspace.join("app"), "demo", None, false).unwrap();
    assert!(matches!(
        service.create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            }
        ),
        Err(WorkspaceError::Unmanaged(_))
    ));
    assert!(!store::metadata_path(&workspace).exists());
    loci::gitops::remove_worktree(&workspace.join("app"), true, false).unwrap();
}

#[test]
fn missing_ownership_does_not_block_directory_removal() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let mut metadata = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    metadata.repositories.clear();
    let workspace = service.workspace_path("demo").unwrap();
    store::write(&workspace, &metadata).unwrap();
    service.remove("demo", false, false).unwrap();
    assert!(!workspace.exists());
}

#[test]
fn inconsistent_lists_and_missing_metadata_never_hide_a_real_linked_worktree() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let original = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let guidance = fs::read(workspace.join("AGENTS.md")).unwrap();
    for corruption in 0..5 {
        let mut metadata = original.clone();
        match corruption {
            0 => metadata.active_repos.clear(),
            1 => metadata.repositories.clear(),
            2 => metadata.active_repos.push("app".into()),
            3 => metadata.repositories.push(metadata.repositories[0].clone()),
            _ => {
                metadata.active_repos.clear();
                metadata.repositories.clear();
                metadata.generated_files.clear();
            }
        }
        store::write(&workspace, &metadata).unwrap();
        let before = fs::read(store::metadata_path(&workspace)).unwrap();
        assert!(service
            .prepare_removal("demo")
            .unwrap()
            .dirty_worktrees
            .is_empty());
        assert!(service.update("demo", Default::default()).is_err());
        assert!(service
            .create(
                "demo",
                CreateOptions {
                    active_repos: vec![source.clone()],
                    ..Default::default()
                }
            )
            .is_err());
        assert_eq!(fs::read(store::metadata_path(&workspace)).unwrap(), before);
        assert_eq!(fs::read(workspace.join("AGENTS.md")).unwrap(), guidance);
        assert!(loci::gitops::is_expected_worktree(
            &source,
            &workspace.join("app"),
            "demo"
        ));
    }
    fs::remove_file(store::metadata_path(&workspace)).unwrap();
    assert!(service.remove("demo", true, false).unwrap().removed);
    assert!(!workspace.exists());
    assert!(!service.remove("demo", false, false).unwrap().removed);
    assert!(source.join(".git").exists());
}

#[test]
fn prepared_removal_accepts_content_changes_after_initial_inventory() {
    for timing in ["before_execution", "during_settings_cleanup"] {
        let temp = fixture();
        let source = repository(temp.path());
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        service
            .create(
                "demo",
                CreateOptions {
                    active_repos: vec![source.clone()],
                    ..Default::default()
                },
            )
            .unwrap();
        let workspace = service.workspace_path("demo").unwrap();
        let inventory = service.prepare_removal("demo").unwrap();
        assert!(inventory.dirty_worktrees.is_empty());
        let change = || {
            fs::write(workspace.join("app").join("README"), "late tracked edit").unwrap();
            fs::write(workspace.join("app").join("untracked"), "late file").unwrap();
            fs::write(workspace.join(".loci").join("new-runtime.log"), "runtime").unwrap();
            fs::create_dir_all(workspace.join("new-directory")).unwrap();
            fs::write(workspace.join("new-directory").join("notes"), "late notes").unwrap();
        };
        if timing == "before_execution" {
            change();
        }
        let outcome = service
            .remove_prepared(inventory, false, false, |_| {
                if timing == "during_settings_cleanup" {
                    change();
                }
                Ok(Vec::new())
            })
            .unwrap();
        assert!(outcome.removed, "{timing}");
        assert!(!workspace.exists(), "{timing}");
        assert!(source.join(".git").exists());
        assert!(loci::gitops::stale_worktrees(temp.path(), &service.work_root).is_empty());
    }
}

#[test]
fn prepared_removal_rejects_a_changed_workspace_selection() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let workspace = service.workspace_path("demo").unwrap();
    let other = service.workspace_path("other").unwrap();
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("keep"), "do not delete").unwrap();
    let mut inventory = service.prepare_removal("demo").unwrap();
    inventory.workspace = other.clone();
    let error = service
        .remove_prepared(inventory, false, false, |_| {
            panic!("must not reach settings for a changed selection")
        })
        .unwrap_err();
    assert!(matches!(error, WorkspaceError::RemovalChanged { .. }));
    assert!(workspace.exists());
    assert_eq!(
        fs::read_to_string(other.join("keep")).unwrap(),
        "do not delete"
    );
}

#[test]
fn removal_settings_failure_restores_local_files_and_original_metadata() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    fs::write(workspace.join(".loci").join("session.log"), "runtime").unwrap();
    fs::write(source.join("README"), "dirty source must survive").unwrap();
    let before = fs::read(store::metadata_path(&workspace)).unwrap();
    let guidance = fs::read(workspace.join("AGENTS.md")).unwrap();
    let inventory = service.prepare_removal("demo").unwrap();
    assert!(inventory.dirty_worktrees.is_empty());
    let result = service.remove_prepared(inventory, true, false, |path| {
        assert_eq!(fs::read(store::metadata_path(path)).unwrap(), before);
        Err(WorkspaceError::InvalidInput(
            "injected settings cleanup failure".into(),
        ))
    });
    assert!(result.is_err());
    assert_eq!(fs::read(store::metadata_path(&workspace)).unwrap(), before);
    assert_eq!(fs::read(workspace.join("AGENTS.md")).unwrap(), guidance);
    assert_eq!(
        fs::read_to_string(workspace.join(".loci").join("session.log")).unwrap(),
        "runtime"
    );
    assert!(loci::gitops::is_expected_worktree(
        &source,
        &workspace.join("app"),
        "demo"
    ));
    let outcome = service
        .remove_prepared(
            service.prepare_removal("demo").unwrap(),
            true,
            false,
            |_| Ok(vec!["settings warning".into()]),
        )
        .unwrap();
    assert!(outcome
        .warnings
        .iter()
        .any(|warning| warning == "settings warning"));
    assert_eq!(
        fs::read_to_string(source.join("README")).unwrap(),
        "dirty source must survive"
    );
}

#[cfg(windows)]
#[test]
fn removal_commit_and_finalization_failures_keep_discoverable_tracking_and_retry() {
    use std::os::windows::fs::OpenOptionsExt;
    for phase in ["worktree", "commit", "metadata", "workspace"] {
        let temp = fixture();
        let source = repository(temp.path());
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        service
            .create(
                "demo",
                CreateOptions {
                    active_repos: vec![source.clone()],
                    agents_file: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let workspace = service.workspace_path("demo").unwrap();
        let runtime = workspace.join(".loci").join("session.log");
        fs::write(&runtime, "runtime").unwrap();
        let before = fs::read(store::metadata_path(&workspace)).unwrap();
        let mut blocker = None;
        let result = service.remove_prepared(
            service.prepare_removal("demo").unwrap(),
            true,
            false,
            |path| {
                let blocked = match phase {
                    "metadata" => store::metadata_path(path),
                    "workspace" => path.to_path_buf(),
                    "worktree" => path.join("app").join("README"),
                    _ => runtime.clone(),
                };
                blocker = Some(
                    fs::OpenOptions::new()
                        .read(true)
                        .share_mode(3)
                        .custom_flags(0x02000000)
                        .open(blocked)
                        .unwrap(),
                );
                Ok(Vec::new())
            },
        );
        let error = result.unwrap_err();
        let recovery = fs::read_dir(&service.work_root)
            .unwrap()
            .map(Result::unwrap)
            .map(|entry| entry.path().join("recovery.json"))
            .find(|path| path.is_file());
        if recovery.is_none() {
            assert_eq!(
                fs::read(store::metadata_path(&workspace)).unwrap(),
                before,
                "{phase}"
            );
            assert!(loci::gitops::is_expected_worktree(
                &source,
                &workspace.join("app"),
                "demo"
            ));
        } else {
            assert!(
                error.to_string().contains("recovery retained"),
                "{phase}: {error}"
            );
            assert!(service.update("demo", Default::default()).is_err());
        }
        if let Some(recovery) = recovery {
            let bytes = fs::read(&recovery).unwrap();
            let mut forged: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            forged["moved"] = serde_json::json!([[source, workspace.join("outside")]]);
            fs::write(&recovery, serde_json::to_vec(&forged).unwrap()).unwrap();
            assert!(service.prepare_removal("demo").is_err());
            assert_eq!(fs::read_to_string(source.join("README")).unwrap(), "test\n");
            fs::write(&recovery, bytes).unwrap();
        }
        drop(blocker);
        let retry = service.prepare_removal("demo").unwrap();
        assert!(
            service
                .remove_prepared(retry, true, false, |_| Ok(Vec::new()))
                .unwrap()
                .removed
        );
        assert!(!workspace.exists(), "{phase}");
        assert!(source.join(".git").is_dir());
        assert!(!fs::read_dir(&service.work_root)
            .unwrap()
            .map(Result::unwrap)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with(".demo.removing.")));
    }
}

#[test]
fn edited_guidance_is_preserved_on_update_and_removed_only_when_owned() {
    for generated in [false, true] {
        let temp = fixture();
        let source = repository(temp.path());
        let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
        service
            .create(
                "demo",
                CreateOptions {
                    active_repos: vec![source],
                    agents_file: generated,
                    ..Default::default()
                },
            )
            .unwrap();
        let workspace = service.workspace_path("demo").unwrap();
        fs::write(workspace.join("AGENTS.md"), "user guidance\n").unwrap();
        let metadata = service
            .update(
                "demo",
                loci::workspace::UpdateOptions {
                    agents_file: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(metadata
            .warnings
            .iter()
            .any(|warning| warning.contains("AGENTS.md")));
        assert_eq!(
            fs::read_to_string(workspace.join("AGENTS.md")).unwrap(),
            "user guidance\n"
        );
        service.remove("demo", true, false).unwrap();
        assert!(!workspace.exists());
    }
}

#[test]
fn missing_checkout_removes_only_recorded_registration() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    fs::remove_dir_all(workspace.join("app")).unwrap();
    let result = service.remove("demo", true, true).unwrap();
    assert_eq!(result.pending_branch_deletions.len(), 1);
    assert!(result.removed);
    assert!(!loci::gitops::registered_worktree(&source, &workspace.join("app"), "demo").unwrap());
}

#[test]
fn missing_checkout_uses_verified_source_hint_outside_code_root() {
    let temp = fixture();
    let source = repository(&temp.path().join("external"));
    let code = temp.path().join("code");
    fs::create_dir_all(&code).unwrap();
    let service = WorkspaceService::new(&code, temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let checkout = workspace.join("app");
    loci::helpers::remove_path(&checkout).unwrap();
    assert!(loci::gitops::has_worktree_registration(&source, &checkout).unwrap());
    service.remove("demo", false, false).unwrap();
    assert!(!workspace.exists());
    assert!(!loci::gitops::has_worktree_registration(&source, &checkout).unwrap());
    assert!(source.join(".git").is_dir());
}

#[test]
fn retained_helpers_reject_mode_change_and_preserve_modified_copies() {
    let temp = fixture();
    let source = repository(temp.path());
    let helper = temp.path().join("docs");
    fs::create_dir(&helper).unwrap();
    fs::write(helper.join("notes"), "original").unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                helper_repos: vec![helper],
                helper_mode: HelperMode::Copy,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let before = fs::read(store::metadata_path(&workspace)).unwrap();
    assert!(service
        .update(
            "demo",
            loci::workspace::UpdateOptions {
                helper_mode: Some(HelperMode::Junction),
                ..Default::default()
            }
        )
        .is_err());
    assert_eq!(fs::read(store::metadata_path(&workspace)).unwrap(), before);
    fs::write(
        workspace.join("helpers").join("docs").join("notes"),
        "edited",
    )
    .unwrap();
    let result = service.remove("demo", true, false).unwrap();
    assert!(result.removed);
    assert!(!workspace.exists());
}

#[test]
fn list_skips_metadata_absence_but_reports_invalid_metadata() {
    let temp = fixture();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let ordinary = service.workspace_path("ordinary").unwrap();
    fs::create_dir_all(&ordinary).unwrap();
    fs::write(ordinary.join("AGENTS.md"), "not a workspace").unwrap();
    assert!(service.get(None).unwrap().is_empty());
    assert!(matches!(
        service.get(Some("ordinary")),
        Err(WorkspaceError::NotFound(_))
    ));
    let valid = service.workspace_path("valid").unwrap();
    fs::create_dir_all(&valid).unwrap();
    store::write(
        &valid,
        &WorkspaceMetadata {
            schema_version: CURRENT_SCHEMA_VERSION,
            name: "valid".into(),
            path: valid.to_string_lossy().into_owned(),
            branch: "valid".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let path = store::metadata_path(&ordinary);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    for contents in [
        "{broken",
        r#"{"schema_version":100,"name":"ordinary","path":"x","branch":"main"}"#,
    ] {
        fs::write(&path, contents).unwrap();
        let (listed, warnings) = service.get_with_warnings(None).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "valid");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("ordinary"));
        assert_eq!(service.get(None).unwrap()[0].name, "valid");
        assert!(matches!(
            service.get(Some("ordinary")),
            Err(WorkspaceError::Io(_))
        ));
        assert!(matches!(
            service.update("ordinary", Default::default()),
            Err(WorkspaceError::Io(_))
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
    }
    assert!(service.remove("ordinary", true, false).unwrap().removed);
    assert!(!ordinary.exists());
}

#[test]
fn duplicate_canonical_destinations_fail_before_mutation() {
    let temp = fixture();
    let first = repository(temp.path());
    let second = repository(&temp.path().join("other"));
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    assert!(matches!(
        service.create(
            "demo",
            CreateOptions {
                active_repos: vec![first.clone(), second],
                ..Default::default()
            }
        ),
        Err(WorkspaceError::InvalidInput(_))
    ));
    assert!(loci::gitops::branch_tip(&first, "demo").is_none());
    assert!(!service.workspace_path("demo").unwrap().exists());
}

#[test]
fn failed_creation_rolls_back_new_branch_before_changed_base_retry() {
    let temp = fixture();
    let source = repository(temp.path());
    let helper = temp.path().join("docs");
    fs::create_dir(&helper).unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let result = service.create(
        "demo",
        CreateOptions {
            active_repos: vec![source.clone()],
            helper_repos: vec![helper],
            helper_mode: HelperMode::Copy,
            agent: Some("does-not-exist".into()),
            ..Default::default()
        },
    );
    assert!(result.is_err());
    assert!(loci::gitops::branch_tip(&source, "demo").is_none());
    assert!(!service.workspace_path("demo").unwrap().exists());
    fs::write(source.join("next"), "next").unwrap();
    assert!(Command::new("git")
        .arg("-C")
        .arg(&source)
        .args(["add", "."])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .arg("-C")
        .arg(&source)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "next"
        ])
        .status()
        .unwrap()
        .success());
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let expected = Command::new("git")
        .arg("-C")
        .arg(&source)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(
        loci::gitops::branch_tip(&source, "demo").unwrap(),
        String::from_utf8(expected.stdout).unwrap().trim()
    );
    service.remove("demo", true, false).unwrap();
}

fn directory_link(source: &Path, destination: &Path) {
    let created =
        loci::helpers::add_helper(destination.parent().unwrap(), source, HelperMode::Junction)
            .unwrap();
    if created != destination {
        fs::rename(created, destination).unwrap();
    }
}

#[test]
fn source_aliases_use_canonical_identity_for_creation_pruning_and_removal() {
    let temp = fixture();
    let source = repository(temp.path());
    let helper = temp.path().join("docs");
    fs::create_dir(&helper).unwrap();
    fs::write(helper.join("keep"), "source").unwrap();
    let aliases = temp.path().join("aliases");
    let active_alias = aliases.join("app-alias");
    let helper_alias = aliases.join("docs-alias");
    directory_link(&source, &active_alias);
    directory_link(&helper, &helper_alias);
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let created = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![active_alias],
                helper_repos: vec![helper_alias.clone()],
                helper_mode: HelperMode::Copy,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(created.active_repos, ["app"]);
    assert_eq!(created.helper_repos, ["docs"]);
    let workspace = service.workspace_path("demo").unwrap();
    fs::create_dir(workspace.join("helpers").join("docs-alias")).unwrap();
    fs::write(
        workspace.join("helpers").join("docs-alias").join("keep"),
        "unmanaged",
    )
    .unwrap();
    let updated = service
        .create(
            "demo",
            CreateOptions {
                helper_repos: vec![helper_alias],
                helper_mode: HelperMode::Copy,
                prune_helpers: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(updated.helper_repos, ["docs"]);
    service.remove("demo", true, false).unwrap();
    assert!(!workspace.join("helpers").join("docs").exists());
    assert!(!workspace.exists());
    assert_eq!(fs::read_to_string(helper.join("keep")).unwrap(), "source");
}

#[test]
fn redirected_workspace_and_helper_container_are_rejected() {
    let temp = fixture();
    let source = repository(temp.path());
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "untouched").unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    directory_link(&outside, &temp.path().join("work").join("demo"));
    assert!(service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            }
        )
        .is_err());
    assert!(service.remove("demo", true, false).is_err());
    loci::helpers::remove_helper(&temp.path().join("work").join("demo")).unwrap();
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    directory_link(&outside, &workspace.join("helpers"));
    assert!(service.remove("demo", true, false).unwrap().removed);
    assert!(!workspace.exists());
    assert_eq!(
        fs::read_to_string(outside.join("keep")).unwrap(),
        "untouched"
    );
}

#[test]
fn partial_helper_copy_is_journaled_and_cleaned_with_created_branch() {
    let temp = fixture();
    let source = repository(temp.path());
    let helper = temp.path().join("docs");
    fs::create_dir(&helper).unwrap();
    fs::write(helper.join("copied-first"), "data").unwrap();
    let nested = temp.path().join("nested");
    fs::create_dir(&nested).unwrap();
    directory_link(&nested, &helper.join("unsupported-link"));
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let result = service.create(
        "demo",
        CreateOptions {
            active_repos: vec![source.clone()],
            helper_repos: vec![helper],
            helper_mode: HelperMode::Copy,
            ..Default::default()
        },
    );
    assert!(result.is_err());
    assert!(loci::gitops::branch_tip(&source, "demo").is_none());
    assert!(!service.workspace_path("demo").unwrap().exists());
    assert!(nested.is_dir());
}

#[cfg(windows)]
#[test]
fn metadata_replacement_failure_restores_every_neovim_generated_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let metadata_path = store::metadata_path(&workspace);
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&fs::read(&metadata_path).unwrap()).unwrap();
    legacy["schema_version"] = 8.into();
    fs::write(&metadata_path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let before = fs::read(&metadata_path).unwrap();
    let blocker = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&metadata_path)
        .unwrap();
    let result = service.update(
        "demo",
        loci::workspace::UpdateOptions {
            neovim: Some(true),
            agent: Some("copilot".into()),
            ..Default::default()
        },
    );
    assert!(result.is_err());
    assert_eq!(fs::read(&metadata_path).unwrap(), before);
    for name in [loci::neovim::BOOTSTRAP_FILE, loci::neovim::LAYOUT_FILE] {
        assert!(!workspace.join(".loci").join(name).exists());
    }
    drop(blocker);
    service.remove("demo", true, false).unwrap();
}

#[test]
fn branch_rollback_preserves_changed_or_in_use_refs() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let tip = loci::gitops::branch_tip(&source, "demo").unwrap();
    assert!(loci::gitops::rollback_branch(&source, "demo", &tip).is_err());
    service.remove("demo", true, false).unwrap();
    assert!(loci::gitops::rollback_branch(&source, "demo", &"0".repeat(40)).is_err());
    assert_eq!(
        loci::gitops::branch_tip(&source, "demo").as_deref(),
        Some(tip.as_str())
    );
}

fn initialize_workspace_submodule(source: &Path, module: &Path) {
    let git = |cwd: &Path, args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(
        source,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            module.to_str().unwrap(),
            "nested module",
        ],
    );
    git(
        source,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "submodule",
        ],
    );
}

#[test]
fn initialized_submodule_removal_is_reversible_and_preserves_dirty_state_without_force() {
    let temp = fixture();
    let source = repository(temp.path());
    let module = repository(&temp.path().join("module-source"));
    initialize_workspace_submodule(&source, &module);
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let checkout = service.workspace_path("demo").unwrap().join("app");
    let output = Command::new("git")
        .arg("-C")
        .arg(&checkout)
        .args([
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
            "--recursive",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let module_checkout = checkout.join("nested module");
    let admin = Command::new("git")
        .arg("-C")
        .arg(&module_checkout)
        .args(["rev-parse", "--absolute-git-dir"])
        .output()
        .unwrap();
    assert!(admin.status.success());
    let admin = PathBuf::from(String::from_utf8(admin.stdout).unwrap().trim());
    fs::create_dir_all(admin.join("info")).unwrap();
    fs::write(admin.join("info").join("exclude"), "ignored.txt\n").unwrap();
    fs::write(
        module_checkout.join("ignored.txt"),
        "ignored content must require consent",
    )
    .unwrap();
    assert!(service
        .prepare_removal("demo")
        .unwrap()
        .dirty_worktrees
        .contains(&module_checkout));
    assert!(service.remove("demo", false, false).is_err());
    fs::write(module_checkout.join("README"), "dirty submodule").unwrap();
    fs::write(module_checkout.join("untracked"), "keep untracked").unwrap();
    assert!(service.remove("demo", false, false).is_err());
    assert_eq!(
        fs::read_to_string(module_checkout.join("README")).unwrap(),
        "dirty submodule"
    );
    assert!(store::metadata_path(&service.workspace_path("demo").unwrap()).is_file());
    service.remove("demo", true, false).unwrap();
    assert!(!checkout.exists());
    assert!(module.join("README").is_file());
}

#[test]
fn clean_initialized_submodule_can_be_removed_without_force() {
    let temp = fixture();
    let source = repository(temp.path());
    let module = repository(&temp.path().join("module-source"));
    initialize_workspace_submodule(&source, &module);
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let checkout = service.workspace_path("demo").unwrap().join("app");
    let output = Command::new("git")
        .arg("-C")
        .arg(&checkout)
        .args([
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(
        source.join("nested module").join("README"),
        "dirty original submodule",
    )
    .unwrap();
    fs::write(module.join("README"), "dirty module source").unwrap();
    assert!(service
        .prepare_removal("demo")
        .unwrap()
        .dirty_worktrees
        .is_empty());
    service.remove("demo", false, false).unwrap();
    assert!(!checkout.exists());
    assert_eq!(
        fs::read_to_string(source.join("nested module").join("README")).unwrap(),
        "dirty original submodule"
    );
    assert_eq!(
        fs::read_to_string(module.join("README")).unwrap(),
        "dirty module source"
    );
}

#[test]
fn lifecycle_operations_do_not_create_lock_sidecars() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let workspace_sidecar = workspace.parent().unwrap().join(".demo.lock");
    let session_sidecar = workspace.join(".loci").join(".session.started.lock");
    assert!(!workspace_sidecar.exists());
    assert!(!session_sidecar.exists());
    service.update("demo", Default::default()).unwrap();
    service
        .prepare_terminal_launcher("demo", "/bin/sh", "launch-linux-terminal.sh")
        .unwrap();
    assert!(!workspace_sidecar.exists());
    assert!(!session_sidecar.exists());
    assert!(workspace.join("app").is_dir());
    service.remove("demo", true, false).unwrap();
    assert!(!workspace.exists());
    assert!(!workspace_sidecar.exists());
}

#[test]
fn removal_cleans_internal_legacy_locks_and_sessions_but_preserves_shared_locks() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let marker = workspace.join(".loci").join(loci::session::MARKER_FILE);
    let workspace_sidecar = workspace.parent().unwrap().join(".demo.lock");
    let session_sidecar = marker.parent().unwrap().join(".session.started.lock");
    fs::write(&workspace_sidecar, b"legacy workspace lock").unwrap();
    fs::write(&session_sidecar, b"legacy session lock").unwrap();
    let marker_bytes = br#"{"schema_version":2,"state":"started","identity":"00000000-0000-0000-0000-000000000001"}"#;
    fs::write(&marker, marker_bytes).unwrap();
    service.update("demo", Default::default()).unwrap();
    assert!(workspace.join("app").is_dir());
    assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
    let removed = service.remove("demo", true, false).unwrap();
    assert!(removed.removed);
    assert!(!workspace.join("app").exists());
    assert_eq!(
        fs::read(workspace_sidecar).unwrap(),
        b"legacy workspace lock"
    );
    assert!(!session_sidecar.exists());
    assert!(!marker.exists());
    assert!(!workspace.exists());
}

#[test]
fn terminal_launchers_preserve_edits_until_workspace_removal() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                launch_command: Some("echo initial".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    assert!(matches!(
        service.prepare_terminal_launcher("demo", "/bin/sh", "../outside.sh"),
        Err(WorkspaceError::InvalidInput(_))
    ));
    let launcher = service
        .prepare_terminal_launcher("demo", "/bin/sh", "launch-linux-terminal.sh")
        .unwrap();
    let relative = Path::new(".loci")
        .join("launch-linux-terminal.sh")
        .to_string_lossy()
        .into_owned();
    let metadata = store::read(&workspace).unwrap();
    assert_eq!(
        metadata.generated_files[&relative],
        loci::helpers::file_fingerprint(&launcher).unwrap()
    );
    assert!(fs::read_to_string(&launcher)
        .unwrap()
        .contains("echo initial"));
    service
        .update(
            "demo",
            loci::workspace::UpdateOptions {
                launch_command: Some("echo updated".into()),
                ..Default::default()
            },
        )
        .unwrap();
    service
        .prepare_terminal_launcher("demo", "/bin/sh", "launch-linux-terminal.sh")
        .unwrap();
    assert!(fs::read_to_string(&launcher)
        .unwrap()
        .contains("echo updated"));
    fs::write(&launcher, "user-edited launcher").unwrap();
    assert!(matches!(
        service.prepare_terminal_launcher("demo", "/bin/sh", "launch-linux-terminal.sh"),
        Err(WorkspaceError::Unmanaged(_))
    ));
    assert_eq!(
        fs::read_to_string(&launcher).unwrap(),
        "user-edited launcher"
    );
    let unowned = workspace.join(".loci").join("launch-macos-terminal.sh");
    fs::write(&unowned, "unowned launcher").unwrap();
    assert!(matches!(
        service.prepare_terminal_launcher("demo", "/bin/sh", "launch-macos-terminal.sh"),
        Err(WorkspaceError::Unmanaged(_))
    ));
    service.remove("demo", true, false).unwrap();
    assert!(!launcher.exists());
    assert!(!unowned.exists());
    assert!(!workspace.exists());
}

#[test]
fn open_inspection_and_launcher_preparation_do_not_mutate_workspace_metadata() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let created = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                launch_command: Some("echo recorded".into()),
                agents_file: true,
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let metadata_path = store::metadata_path(&workspace);
    let metadata_before = fs::read(&metadata_path).unwrap();
    let agents_before = fs::read(workspace.join("AGENTS.md")).unwrap();
    let inspected = service.inspect_for_open("demo").unwrap();
    assert_eq!(inspected, created);
    assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before);
    assert_eq!(
        fs::read(workspace.join("AGENTS.md")).unwrap(),
        agents_before
    );

    let launcher = service
        .prepare_terminal_launcher_for_open(
            "demo",
            inspected.effective_launch_command.as_deref(),
            "/bin/sh",
            "launch-linux-terminal.sh",
        )
        .unwrap();
    let launcher_before = fs::read(&launcher).unwrap();
    assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before);
    service
        .prepare_terminal_launcher_for_open(
            "demo",
            inspected.effective_launch_command.as_deref(),
            "/bin/sh",
            "launch-linux-terminal.sh",
        )
        .unwrap();
    assert_eq!(fs::read(&launcher).unwrap(), launcher_before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o644)).unwrap();
        service
            .prepare_terminal_launcher_for_open(
                "demo",
                inspected.effective_launch_command.as_deref(),
                "/bin/sh",
                "launch-linux-terminal.sh",
            )
            .unwrap();
        assert_ne!(
            fs::metadata(&launcher).unwrap().permissions().mode() & 0o111,
            0
        );
    }
    fs::write(&launcher, b"user edit").unwrap();
    assert!(matches!(
        service.prepare_terminal_launcher_for_open(
            "demo",
            inspected.effective_launch_command.as_deref(),
            "/bin/sh",
            "launch-linux-terminal.sh",
        ),
        Err(WorkspaceError::Unmanaged(_))
    ));
    assert_eq!(fs::read(&launcher).unwrap(), b"user edit");
    assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before);
}

#[cfg(unix)]
#[test]
fn open_rejects_a_redirected_launcher_even_when_target_bytes_match() {
    use std::os::unix::fs::symlink;

    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    let created = service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                launch_command: Some("echo recorded".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let launcher = workspace.join(".loci").join("launch-linux-terminal.sh");
    let external = temp.path().join("external-launcher.sh");
    let desired = loci::integrations::terminal_launcher_script_contents(
        &workspace,
        created.effective_launch_command.as_deref(),
        "/bin/sh",
    );
    fs::write(&external, &desired).unwrap();
    symlink(&external, &launcher).unwrap();

    assert!(service
        .prepare_terminal_launcher_for_open(
            "demo",
            created.effective_launch_command.as_deref(),
            "/bin/sh",
            "launch-linux-terminal.sh",
        )
        .is_err());
    assert_eq!(fs::read(&external).unwrap(), desired);
    assert!(launcher
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
}

#[test]
fn open_refreshes_only_recorded_unedited_launcher_bytes_without_metadata_writes() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                launch_command: Some("echo initial".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let launcher = service
        .prepare_terminal_launcher("demo", "/bin/sh", "launch-linux-terminal.sh")
        .unwrap();
    let metadata_path = store::metadata_path(&workspace);
    let metadata_before = fs::read(&metadata_path).unwrap();
    service
        .prepare_terminal_launcher_for_open(
            "demo",
            Some("echo invocation-only"),
            "/bin/sh",
            "launch-linux-terminal.sh",
        )
        .unwrap();
    assert!(fs::read_to_string(&launcher)
        .unwrap()
        .contains("echo invocation-only"));
    assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before);
}

#[test]
fn open_refreshes_its_untracked_generated_launcher_after_a_workspace_update() {
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                launch_command: Some("echo initial".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let launcher = service
        .prepare_terminal_launcher_for_open(
            "demo",
            Some("echo initial"),
            "/bin/sh",
            "launch-linux-terminal.sh",
        )
        .unwrap();
    assert!(fs::read_to_string(&launcher)
        .unwrap()
        .contains("echo initial"));

    let updated = service
        .update(
            "demo",
            UpdateOptions {
                launch_command: Some("echo updated".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let metadata_path = store::metadata_path(&workspace);
    let metadata_before_open = fs::read(&metadata_path).unwrap();
    service
        .prepare_terminal_launcher_for_open(
            "demo",
            updated.effective_launch_command.as_deref(),
            "/bin/sh",
            "launch-linux-terminal.sh",
        )
        .unwrap();

    let contents = fs::read_to_string(&launcher).unwrap();
    assert!(contents.contains("echo updated"));
    assert!(!contents.contains("echo initial"));
    assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before_open);
}

#[cfg(windows)]
#[test]
fn terminal_launcher_metadata_failure_restores_existing_bytes_and_removes_new_files() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = fixture();
    let source = repository(temp.path());
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                launch_command: Some("echo initial".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let linux = service
        .prepare_terminal_launcher("demo", "/bin/sh", "launch-linux-terminal.sh")
        .unwrap();
    let before = fs::read(&linux).unwrap();
    service
        .update(
            "demo",
            loci::workspace::UpdateOptions {
                launch_command: Some("echo updated".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let metadata_path = store::metadata_path(&workspace);
    let metadata_before = fs::read(&metadata_path).unwrap();
    let blocker = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&metadata_path)
        .unwrap();
    assert!(service
        .prepare_terminal_launcher("demo", "/bin/sh", "launch-linux-terminal.sh")
        .is_err());
    assert_eq!(fs::read(&linux).unwrap(), before);
    assert!(service
        .prepare_terminal_launcher("demo", "/bin/sh", "launch-macos-terminal.sh")
        .is_err());
    assert!(!workspace
        .join(".loci")
        .join("launch-macos-terminal.sh")
        .exists());
    assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before);
    drop(blocker);
    service.remove("demo", true, false).unwrap();
    assert!(!workspace.exists());
}

#[test]
fn multi_repository_preflight_rejects_locked_checkout_without_staging_other_repositories() {
    let temp = fixture();
    let first = repository(temp.path());
    let second = repository(&temp.path().join("second-source"));
    let renamed = second.with_file_name("second");
    fs::rename(second, &renamed).unwrap();
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![first.clone(), renamed.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let output = Command::new("git")
        .arg("-C")
        .arg(&renamed)
        .args(["worktree", "lock"])
        .arg(workspace.join("second"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(service.remove("demo", true, false).is_err());
    assert!(loci::gitops::is_expected_worktree(
        &first,
        &workspace.join("app"),
        "demo"
    ));
    assert!(loci::gitops::is_expected_worktree(
        &renamed,
        &workspace.join("second"),
        "demo"
    ));
    let output = Command::new("git")
        .arg("-C")
        .arg(&renamed)
        .args(["worktree", "unlock"])
        .arg(workspace.join("second"))
        .output()
        .unwrap();
    assert!(output.status.success());
    service.remove("demo", true, false).unwrap();
}

#[cfg(windows)]
#[test]
fn failed_metadata_commit_restores_submodule_worktree_and_administration() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = fixture();
    let source = repository(temp.path());
    let module = repository(&temp.path().join("module-source"));
    initialize_workspace_submodule(&source, &module);
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let workspace = service.workspace_path("demo").unwrap();
    let checkout = workspace.join("app");
    let output = Command::new("git")
        .arg("-C")
        .arg(&checkout)
        .args([
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let nested = checkout.join("nested module");
    let gitfile = fs::read(nested.join(".git")).unwrap();
    fs::write(nested.join("README"), "dirty preserved").unwrap();
    fs::write(nested.join("untracked"), "untracked preserved").unwrap();
    let blocker = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(store::metadata_path(&workspace))
        .unwrap();
    let error = service
        .update(
            "demo",
            loci::workspace::UpdateOptions {
                remove_active_repos: vec!["app".into()],
                force: true,
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(
        !error.to_string().contains("rollback incomplete"),
        "{error}"
    );
    assert_eq!(fs::read(nested.join(".git")).unwrap(), gitfile);
    assert_eq!(
        fs::read_to_string(nested.join("README")).unwrap(),
        "dirty preserved"
    );
    assert_eq!(
        fs::read_to_string(nested.join("untracked")).unwrap(),
        "untracked preserved"
    );
    let status = Command::new("git")
        .arg("-C")
        .arg(&nested)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    assert!(loci::gitops::is_expected_worktree(
        &source, &checkout, "demo"
    ));
    drop(blocker);
    service.remove("demo", true, false).unwrap();
}

fn git_ok(repository: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn branch_exists(repository: &Path, branch: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repository)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .status()
        .unwrap()
        .success()
}

#[test]
fn update_after_branch_switch_adds_repositories_on_the_recorded_branch() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let second = repository(&temp.path().join("second"));
    let second = {
        let renamed = temp.path().join("second").join("api");
        fs::rename(&second, &renamed).unwrap();
        renamed
    };
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source],
                ..Default::default()
            },
        )
        .unwrap();
    let checkout = temp.path().join("work/demo/app");
    git_ok(&checkout, &["switch", "-q", "-c", "feature"]);

    let updated = service
        .update(
            "demo",
            UpdateOptions {
                add_active_repos: vec![second],
                ..Default::default()
            },
        )
        .unwrap();

    assert_eq!(updated.branch, "demo");
    assert_eq!(current_branch(&checkout), "feature");
    assert_eq!(current_branch(&temp.path().join("work/demo/api")), "demo");

    git_ok(&checkout, &["switch", "-q", "--detach"]);
    service.update("demo", UpdateOptions::default()).unwrap();
}

#[test]
fn full_removal_preserves_branches_after_a_branch_switch() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let base = current_branch(&source);
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                base_ref: Some(base),
                ..Default::default()
            },
        )
        .unwrap();
    // The switched-to branch is merged into the base, so only the switch
    // keeps it from being deleted.
    git_ok(
        &temp.path().join("work/demo/app"),
        &["switch", "-q", "-c", "feature"],
    );

    let outcome = service.remove("demo", false, true).unwrap();

    assert!(outcome.removed);
    assert_eq!(outcome.branch_outcomes.len(), 1);
    assert_eq!(outcome.branch_outcomes[0].branch, "feature");
    assert_eq!(outcome.branch_outcomes[0].local.status, "preserved");
    assert!(outcome.branch_outcomes[0]
        .local
        .reason
        .as_deref()
        .unwrap()
        .contains("workspace branch demo"));
    assert!(branch_exists(&source, "feature"));
    assert!(branch_exists(&source, "demo"));
}

#[test]
fn update_delete_branch_keeps_a_switched_branch() {
    let temp = TempDir::new().unwrap();
    let source = repository(temp.path());
    let base = current_branch(&source);
    let service = WorkspaceService::new(temp.path(), temp.path().join("work"));
    service
        .create(
            "demo",
            CreateOptions {
                active_repos: vec![source.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    let checkout = temp.path().join("work/demo/app");
    git_ok(&checkout, &["switch", "-q", "-c", "feature"]);
    // With an upstream and nothing ahead, the branch would be deleted if
    // cleanup followed the checked-out branch.
    git_ok(&checkout, &["branch", "-q", "--set-upstream-to", &base]);

    let pending = service
        .update(
            "demo",
            UpdateOptions {
                remove_active_repos: vec!["app".into()],
                delete_branch: true,
                ..Default::default()
            },
        )
        .unwrap();

    assert!(pending.active_repos.is_empty());
    assert!(branch_exists(&source, "feature"));
}
