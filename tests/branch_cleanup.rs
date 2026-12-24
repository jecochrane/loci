use loci::gitops::{cleanup_workspace_branch, preview_workspace_branch};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

fn git(repository: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn commit(repository: &Path, message: &str) {
    git(repository, &["add", "."]);
    git(
        repository,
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
}

fn squash_fixture() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo = temp.path();
    git(repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("README"), "initial\n").unwrap();
    commit(repo, "initial");
    git(repo, &["checkout", "-qb", "feature"]);
    fs::write(repo.join("feature"), "first change\n").unwrap();
    commit(repo, "first feature commit");
    fs::write(repo.join("feature"), "complete feature\n").unwrap();
    commit(repo, "second feature commit");
    git(repo, &["checkout", "-q", "main"]);
    // The squash need not have the same tree as the feature branch.
    fs::write(repo.join("base-only"), "independent base work\n").unwrap();
    commit(repo, "independent base work");
    git(
        repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "merge",
            "--squash",
            "feature",
        ],
    );
    commit(repo, "squashed feature");
    temp
}

fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn visit(root: &Path, path: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, files);
            } else {
                files.push((
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(path).unwrap(),
                ));
            }
        }
    }
    let mut files = Vec::new();
    visit(root, root, &mut files);
    files.sort();
    files
}

#[test]
fn squash_cleanup_preview_is_read_only_and_execution_deletes_local_branch() {
    let temp = squash_fixture();
    let repo = temp.path();
    fs::write(repo.join("later"), "base advanced after squash\n").unwrap();
    commit(repo, "later base work");
    // Cleanup must not use or change the source checkout or its index.
    fs::write(repo.join("README"), "uncommitted source work\n").unwrap();
    fs::write(repo.join("staged"), "staged source work\n").unwrap();
    git(repo, &["add", "staged"]);
    git(repo, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(
        repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    let base = Some("refs/remotes/origin/HEAD");
    let before = snapshot(repo);
    let preview = preview_workspace_branch(repo, "feature", base, true, false);
    assert_eq!(preview.local.status, "would_delete", "{preview:?}");
    assert_eq!(preview.remote.status, "not_requested");
    assert_eq!(snapshot(repo), before);

    let status = git(repo, &["status", "--porcelain"]);
    let outcome = cleanup_workspace_branch(repo, "feature", base, true, false);
    assert_eq!(outcome.local.status, "deleted", "{outcome:?}");
    assert_eq!(outcome.remote.status, "not_requested");
    assert!(git(repo, &["branch", "--list", "feature"]).is_empty());
    assert_eq!(git(repo, &["status", "--porcelain"]), status);
    assert_eq!(
        fs::read_to_string(repo.join("README")).unwrap(),
        "uncommitted source work\n"
    );
}

#[test]
fn squash_cleanup_preserves_additional_work_and_conflicts() {
    for conflicting in [false, true] {
        let temp = squash_fixture();
        let repo = temp.path();
        git(repo, &["checkout", "-q", "feature"]);
        if conflicting {
            fs::write(repo.join("feature"), "unmerged feature edit\n").unwrap();
        } else {
            fs::write(repo.join("extra"), "not included in squash\n").unwrap();
        }
        commit(repo, "work after squash");
        git(repo, &["checkout", "-q", "main"]);
        if conflicting {
            fs::write(repo.join("feature"), "different base edit\n").unwrap();
            commit(repo, "conflicting base work");
        }
        let tip = git(repo, &["rev-parse", "feature"]);
        let preview = preview_workspace_branch(repo, "feature", Some("main"), true, false);
        assert_eq!(preview.local.status, "preserved", "{preview:?}");
        let outcome = cleanup_workspace_branch(repo, "feature", Some("main"), true, false);
        assert_eq!(outcome.local.status, "preserved", "{outcome:?}");
        assert_eq!(git(repo, &["rev-parse", "feature"]), tip);
    }
}

#[test]
fn squash_cleanup_does_not_trust_custom_merge_drivers() {
    let temp = squash_fixture();
    let repo = temp.path();
    fs::write(repo.join(".gitattributes"), "feature merge=discard\n").unwrap();
    fs::write(repo.join("feature"), "base edit after squash\n").unwrap();
    commit(repo, "base edit and custom merge attribute");
    git(repo, &["config", "merge.discard.driver", "true"]);
    git(repo, &["checkout", "-q", "feature"]);
    fs::write(repo.join("feature"), "unmerged feature edit\n").unwrap();
    commit(repo, "unmerged feature edit");
    git(repo, &["checkout", "-q", "main"]);

    let before = snapshot(repo);
    let preview = preview_workspace_branch(repo, "feature", Some("main"), true, false);
    assert_eq!(preview.local.status, "preserved", "{preview:?}");
    assert_eq!(snapshot(repo), before);
    let outcome = cleanup_workspace_branch(repo, "feature", Some("main"), true, false);
    assert_eq!(outcome.local.status, "preserved", "{outcome:?}");
    assert!(!git(repo, &["branch", "--list", "feature"]).is_empty());
}

#[test]
fn squash_cleanup_preserves_missing_base_and_reports_unresolvable_base() {
    let temp = squash_fixture();
    let repo = temp.path();
    for (base, expected) in [(None, "preserved"), (Some("missing"), "failed")] {
        let preview = preview_workspace_branch(repo, "feature", base, true, true);
        assert_eq!(preview.local.status, expected, "{preview:?}");
        assert_eq!(preview.remote.status, expected, "{preview:?}");
        let outcome = cleanup_workspace_branch(repo, "feature", base, true, true);
        assert_eq!(outcome.local.status, expected, "{outcome:?}");
        assert_eq!(outcome.remote.status, expected, "{outcome:?}");
    }
    assert!(!git(repo, &["branch", "--list", "feature"]).is_empty());
}

#[test]
fn squash_cleanup_revalidates_tracked_remote_content() {
    for remote_has_extra_work in [false, true] {
        let temp = squash_fixture();
        let remote = TempDir::new().unwrap();
        let repo = temp.path();
        git(remote.path(), &["init", "--bare", "-q"]);
        git(
            repo,
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );
        git(repo, &["push", "-u", "origin", "feature"]);
        if remote_has_extra_work {
            git(repo, &["checkout", "-qb", "remote-extra", "feature"]);
            fs::write(repo.join("remote-only"), "unmerged remote work\n").unwrap();
            commit(repo, "remote-only work");
            git(repo, &["push", "origin", "HEAD:feature"]);
            git(repo, &["checkout", "-q", "main"]);
        }
        let preview = preview_workspace_branch(repo, "feature", Some("main"), true, true);
        assert_eq!(preview.local.status, "would_delete", "{preview:?}");
        assert_eq!(
            preview.remote.status, "requires_revalidation",
            "{preview:?}"
        );
        let outcome = cleanup_workspace_branch(repo, "feature", Some("main"), true, true);
        assert_eq!(outcome.local.status, "deleted", "{outcome:?}");
        assert_eq!(
            outcome.remote.status,
            if remote_has_extra_work {
                "preserved"
            } else {
                "deleted"
            },
            "{outcome:?}"
        );
        let remote_ref = git(repo, &["ls-remote", "--heads", "origin", "feature"]);
        assert_eq!(remote_ref.is_empty(), !remote_has_extra_work);
    }
}
