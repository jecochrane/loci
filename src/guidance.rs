//! User-facing guidance and diagnostics.

use crate::model::{HelperMode, WorkspaceMetadata, WorkspacePurpose};
use std::{fs, io, path::Path, process::Command};

// Claude imports relative paths outside Markdown code spans:
// https://code.claude.com/docs/en/memory#import-additional-files
pub const CLAUDE_ADAPTER: &str = "@AGENTS.md\n";

pub fn write_agents_file(
    workspace: &Path,
    metadata: &WorkspaceMetadata,
    description: Option<&str>,
) -> io::Result<()> {
    let mut content = format!("# Agent workspace: {}\n\n", metadata.name);
    if let Some(description) = description.filter(|value| !value.is_empty()) {
        content.push_str(description);
        content.push_str("\n\n");
    }
    content.push_str("This directory is a **scoped workspace** created by `LOCI`. Treat its contents as the complete set of repositories in this workspace. Do not reach outside this folder for other repositories.\n\n");
    if metadata.purpose == Some(WorkspacePurpose::Orchestrator) {
        content.push_str("## Orchestrator purpose\n\n");
        content.push_str("Coordinate explicitly requested tasks and repositories. This control workspace may intentionally contain no repositories; do not infer a project or browse outside it to discover one. Confirm the task, repository paths, and intended changes before starting implementation.\n\n");
        content.push_str("Before creating a child workspace, run `loci get --detailed --json` to discover existing LOCI workspaces. Match only an explicitly requested workspace name or active repository path. Invalid workspace metadata is reported as a warning and does not hide other valid workspaces. An existing entry is registered and resumable, but is not necessarily a currently running process.\n\n");
        content.push_str("For an existing Copilot workspace with `agent_session_id`, change to its active repository path (or the workspace path when it has no repository) and invoke `copilot --resume=<agent_session_id> -p \"<handoff>\" --allow-all-tools --silent`. Include the task, acceptance criteria, repository selection, and constraints. If the persisted session has never been started, use `--session-id=<agent_session_id>` for the first invocation. Do not create a duplicate workspace merely to deliver a request. Claude and Codex do not currently have an equivalent exact-session relay in LOCI; open their recorded workspace session instead.\n\n");
        content.push_str("For requested implementation work, use `loci new <name> --active-repo <repository-path> --agent <agent>` to create a separate child workspace. Select the agent explicitly (`copilot`, `claude`, or `codex`) and quote paths as required by the current shell. This is a narrow exception to the scope rule: the CLI may create the requested workspace and worktrees from explicitly supplied repositories; it does not authorize browsing or editing source repositories outside this workspace.\n\n");
        content.push_str("Use `--open` during creation or `loci open <name>` afterward to open the child workspace. The standalone `open` command runs in the current terminal by default; pass `--new-window` when a separate terminal is required. `open` is launch-only and does not update repositories, profiles, guidance, or workspace metadata. Give its agent a handoff containing the task, repository selection, acceptance criteria, and relevant constraints in that workspace's session. The CLI does not automatically relay tasks across sessions. Each child must follow its own scoped guidance; helpers remain read-only references. Track outcomes and report blockers without assuming a particular shell, model, personal repository, or agent tool API.\n\n");
        content.push_str("Any change or implementation that touches a tracked workspace's repository must be relayed to that workspace's own agent session, or to a newly created child workspace, rather than performed directly from the orchestrator. Quick read-only investigation such as `git status`, `git log`, or reading file contents may be done directly without relaying because it does not modify repository state.\n\n");
        content.push_str("When relaying independent tasks to multiple existing Copilot workspaces, fan them out concurrently using separate background `copilot --resume` invocations rather than waiting for each one sequentially. Wait for every relay to finish, then consolidate their outcomes, changes, and blockers into one report to the user. Keep dependent tasks ordered.\n\n");
        content.push_str("Do not commit or push in this workspace or a child workspace without explicit user approval.\n\n");
    }
    if let Some(work_item) = metadata.work_item.as_deref() {
        content.push_str("## Work item\n\n");
        content.push_str(&format!(
            "This workspace tracks the following work item: `{work_item}`.\n\n"
        ));
        content.push_str("Treat this work item as the **source of truth** for the plan: its description, acceptance criteria, and linked discussion define what success looks like for this workspace. Ground your plan in it and keep your work aligned to it.\n\n");
        content.push_str("If the human developer asks you to do something that conflicts with the work item (contradicts its workspace, acceptance criteria, or intent), **stop and confirm** before proceeding. Point out the specific conflict, ask whether they really want to deviate, and offer to update the work item (or ask them to) so it stays the source of truth. Only continue once they've confirmed the intended direction.\n\n");
    }
    content.push_str("## Active repositories (editable)\n\n");
    if metadata.active_repos.is_empty() {
        content.push_str("- (none)\n");
    } else {
        if metadata.purpose == Some(WorkspacePurpose::Orchestrator) {
            content.push_str("These are git worktrees. Make changes only for explicitly requested tasks; commits and pushes require explicit user approval.\n\n");
        } else {
            content.push_str(
                "These are git worktrees. Make all feature changes here; commit and push normally.\n\n",
            );
        }
        for repository in &metadata.active_repos {
            let branch = branch_name(&Path::new(&metadata.path).join(repository))
                .unwrap_or_else(|| metadata.branch.clone());
            content.push_str(&format!("- `./{repository}/` - on branch `{branch}`\n"));
        }
    }
    content.push_str("\n## Helper repositories (READ-ONLY reference)\n\n");
    if metadata.helper_repos.is_empty() {
        content.push_str("- (none)\n");
    } else {
        let kind = match metadata.helper_mode {
            HelperMode::Junction => "directory junctions to the live repos",
            HelperMode::Copy => "frozen copies",
        };
        content.push_str(&format!("Under `./helpers/` ({kind}). Use these only for reference, context, and instructions. **Do not edit** files under `helpers/` - changes there would affect the real repositories and are out of scope for this feature.\n\n"));
        for repository in &metadata.helper_repos {
            content.push_str(&format!("- `./helpers/{repository}/` - read-only\n"));
        }
    }
    content.push_str("\n## Working directories\n\n");
    content.push_str("- The workspace root is a container for repositories and workspace metadata; it may not itself be a repository.\n");
    content.push_str("- Run repository-specific commands from the applicable active repository directory listed above.\n");
    content.push_str("- Run version-control, build, test, lint, and dependency commands from that repository unless the command explicitly targets the workspace root.\n");
    content.push_str("- Do not assume similarly named directories at the workspace root belong to an active repository.\n");
    content.push_str("- Follow each repository's own `AGENTS.md`, contributor guidance, and toolchain configuration after entering that repository.\n\n");
    content.push_str("Repository and branch information in this file reflects workspace creation or the last metadata update and may become stale. Verify the current branch, upstream, and working-tree state before performing version-control operations.\n");
    if metadata.persist_agent_session {
        if metadata.purpose == Some(WorkspacePurpose::Orchestrator)
            && metadata.agent.as_deref() == Some("codex")
        {
            content.push_str("\n## Agent session\n\nThis workspace uses `codex` initially and `codex resume` on subsequent launches. Codex opens its session picker; select the intended workspace session because LOCI cannot assign Codex's generated session ID up front.\n\n");
        } else {
            content.push_str("\n## Agent session\n\nThis workspace is configured to reopen the same persisted agent session when it is relaunched.\n\n");
        }
        if let Some(name) = metadata.agent_session_name.as_deref() {
            content.push_str(&format!("- Session name: `{name}`\n"));
        }
        if let Some(id) = metadata.agent_session_id.as_deref() {
            content.push_str(&format!("- Session ID: `{id}`\n"));
        }
    }
    content.push_str("\n## One-off scripts\n\n");
    content.push_str("- When the user requests a temporary script to run or deploy something, save it in the `scripts` directory at the workspace root, outside the active repositories. This is an explicit exception to the active-repository-only editing rule, not permission to modify repositories from an orchestrator.\n");
    content.push_str("- Before writing, verify that the resolved script location is outside all Git worktrees so it will not be included in repository commits. Do not assume the workspace root is untracked; if the location is inside a worktree, stop and agree on a safe location with the user.\n");
    content.push_str("- Leave the script available for the user and report its full path, usage, prerequisites, and any deployment risks. Do not delete it during task cleanup; temporary means outside the maintained codebase, not disposable when the agent finishes.\n");
    content.push_str("- Removing the workspace deletes these scripts; review the removal preview and preserve anything needed first.\n");
    content.push_str("- Do not embed secrets or credentials; accept them through an appropriate secure mechanism.\n");
    content.push_str("- Reusable scripts intended for ongoing maintenance belong in the appropriate repository unless the user requests otherwise.\n");
    content.push_str("\n## Git workflow\n\n");
    content.push_str("- Start new work from a fresh `main`: fetch `origin`, update `main` with `--ff-only`, then create the feature branch.\n");
    content.push_str("- For long-running branches, sync with `origin/main`; rebase when repository policy requires it or meaningful upstream changes or conflicts require resolution, rather than rebasing solely by default.\n");
    content.push_str("- Resolve conflicts early while they are small; avoid letting a branch drift far behind `main`.\n");
    content.push_str(
        "- Keep commits focused and avoid unrelated formatting/refactors during feature work.\n",
    );
    content.push_str("- Before finalizing a PR, update against `origin/main`; rebase if required by repository policy or meaningful upstream changes or merge conflicts. Run relevant tests, and use `--force-with-lease` only after rebasing an already-pushed branch and only when that rewrite is safe.\n");
    content.push_str("- Do not commit or push without explicit user confirmation.\n\n");
    content.push_str("## Pull request design and review\n\n");
    content.push_str("- Before implementation, organize work into logical, reviewable slices. Each PR should solve one clearly stated problem and include its related tests and documentation.\n");
    content.push_str("- Prefer cohesive changes over arbitrary line-count limits. Keep tightly coupled changes together when splitting them would make review harder; separate unrelated behavior changes, refactors, and cleanup even when they touch the same files.\n");
    content.push_str("- Each PR should build, pass relevant checks, and be safe to merge on its own after any prerequisites. Do not expose incomplete behavior.\n");
    content.push_str("- For multi-PR work, describe the intended sequence and dependencies before coding. Link prerequisite and follow-up PRs in their descriptions so reviewers can trace the logical progression.\n");
    content.push_str("- Reassess the boundary when scope grows. Flag work outside the agreed purpose and agree on a separate slice rather than silently expanding the PR.\n");
    content.push_str("- PR descriptions should explain the problem, the meaningful changes, validation performed, dependencies, and what is intentionally deferred. Update these details as the scope changes.\n");
    content.push_str("- Keep each PR's commits focused and logically ordered so the implementation path is easy to follow.\n\n");
    content.push_str("## Pull requests and CI\n\n");
    content.push_str("- For repositories that use pull requests, verify whether an existing branch's pull request is open, merged, or closed before pushing.\n");
    content.push_str("- After pushing or opening a pull request, verify that the expected CI run was created and inspect its final result.\n");
    content.push_str("- Do not assume that pushing to a branch associated with a merged pull request will trigger pull-request CI.\n\n");
    content.push_str("## Documentation and changelog\n\n");
    content.push_str("- When updating docs or changelogs, keep content grouped under distinct release headings and avoid repeating the same section labels for a single release.\n");
    content.push_str("- Use a single `## [Unreleased]` or versioned release section per release and aggregate related changes there; `Unreleased` means pending changes for an upcoming release.\n\n");
    content.push_str("## Rules\n\n- Keep user-facing responses concise and focused on the result and essential details.\n- Keep code changes as small and simple as the task allows. Follow KISS: prefer the simplest clear solution, reuse existing patterns, and avoid unnecessary abstractions, dependencies, or scaffolding.\n- Write only the code needed to meet the requirements; prefer a much smaller implementation when it works just as well. Add complexity or code only for a compelling, concrete reason.\n- Edit only files under the active repositories listed above, except for user-requested one-off scripts as described in One-off scripts.\n- Search and globbing should stay within this workspace folder.\n- `helpers/` is reference-only; never modify it.\n- Prefer readable wrapping and clear structure, but do not reflow content solely to hit a character-count target.\n- Each active repo's own instructions still apply: `.github/copilot-instructions.md` or `AGENTS.md`.\n");
    crate::persistence::atomic_write(&workspace.join("AGENTS.md"), content.as_bytes())
}

pub fn read_description(workspace: &Path, name: &str) -> Option<String> {
    let content = fs::read_to_string(workspace.join("AGENTS.md")).ok()?;
    let scope = "This directory is a **scoped workspace**";
    let prefix = content.split_once(scope)?.0;
    let title = format!("# Agent workspace: {name}\n\n");
    let description = prefix.strip_prefix(&title)?.trim();
    (!description.is_empty()).then(|| description.to_owned())
}

fn branch_name(path: &Path) -> Option<String> {
    Command::new("git")
        .args([
            "-C",
            path.to_string_lossy().as_ref(),
            "branch",
            "--show-current",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HelperMode;

    #[test]
    fn agents_guidance_includes_scope_work_item_helpers_and_session() {
        let temp = tempfile::tempdir_in("target").unwrap();
        let metadata = WorkspaceMetadata {
            name: "demo".into(),
            path: temp.path().display().to_string(),
            branch: "demo".into(),
            active_repos: vec!["app".into()],
            helper_repos: vec!["reference".into()],
            helper_mode: HelperMode::Copy,
            work_item: Some("WORK-1".into()),
            persist_agent_session: true,
            agent_session_name: Some("LOCI: demo".into()),
            agent_session_id: Some("session-1".into()),
            ..Default::default()
        };
        write_agents_file(temp.path(), &metadata, Some("Description")).unwrap();
        let content = fs::read_to_string(temp.path().join("AGENTS.md")).unwrap();
        for expected in [
            "scoped workspace",
            "WORK-1",
            "Active repositories (editable)",
            "frozen copies",
            "Session name",
            "Working directories",
            "workspace root is a container",
            "applicable active repository directory",
            "may become stale",
            "current branch, upstream, and working-tree state",
            "Git workflow",
            "rebase when repository policy requires it",
            "rebase if required by repository policy",
            "use `--force-with-lease` only after rebasing",
            "Pull requests and CI",
            "existing branch's pull request is open, merged, or closed",
            "expected CI run was created",
            "merged pull request will trigger pull-request CI",
        ] {
            assert!(content.contains(expected), "missing {expected}");
        }
    }

    #[test]
    fn orchestrator_guidance_is_scoped_portable_and_honest_about_handoff() {
        let temp = tempfile::tempdir_in("target").unwrap();
        let metadata = WorkspaceMetadata {
            name: "control".into(),
            path: temp.path().display().to_string(),
            purpose: Some(WorkspacePurpose::Orchestrator),
            agent: Some("codex".into()),
            persist_agent_session: true,
            ..Default::default()
        };
        write_agents_file(temp.path(), &metadata, Some("Coordinator")).unwrap();
        let content = fs::read_to_string(temp.path().join("AGENTS.md")).unwrap();
        for expected in [
            "Orchestrator purpose",
            "explicitly requested tasks and repositories",
            "separate child workspace",
            "loci get --detailed --json",
            "does not hide other valid workspaces",
            "copilot --resume=<agent_session_id>",
            "Do not create a duplicate workspace",
            "must be relayed to that workspace's own agent session",
            "Quick read-only investigation",
            "does not modify repository state",
            "fan them out concurrently",
            "separate background `copilot --resume` invocations",
            "consolidate their outcomes",
            "Keep dependent tasks ordered",
            "narrow exception to the scope rule",
            "does not authorize browsing or editing source repositories",
            "loci open <name>",
            "current terminal by default",
            "`--new-window`",
            "launch-only",
            "does not automatically relay tasks",
            "helpers remain read-only",
            "without explicit user approval",
            "Codex opens its session picker",
            "cannot assign Codex's generated session ID",
        ] {
            assert!(content.contains(expected), "missing {expected}");
        }
        assert!(!content.contains("commit and push normally"));
        assert!(!content.contains("reopen the same persisted agent session"));
        assert_eq!(
            read_description(temp.path(), "control").as_deref(),
            Some("Coordinator")
        );
        assert_eq!(CLAUDE_ADAPTER, "@AGENTS.md\n");
    }

    #[test]
    fn reviewable_pr_guidance_is_generated_for_every_workspace_purpose() {
        let temp = tempfile::tempdir_in("target").unwrap();
        for purpose in [None, Some(WorkspacePurpose::Orchestrator)] {
            let metadata = WorkspaceMetadata {
                name: "demo".into(),
                path: temp.path().display().to_string(),
                purpose,
                ..Default::default()
            };
            write_agents_file(temp.path(), &metadata, None).unwrap();
            let content = fs::read_to_string(temp.path().join("AGENTS.md")).unwrap();
            for expected in [
                "## Pull request design and review",
                "logical, reviewable slices",
                "related tests and documentation",
                "cohesive changes over arbitrary line-count limits",
                "separate unrelated behavior changes",
                "safe to merge on its own after any prerequisites",
                "intended sequence and dependencies before coding",
                "Link prerequisite and follow-up PRs",
                "rather than silently expanding the PR",
                "validation performed, dependencies, and what is intentionally deferred",
                "commits focused and logically ordered",
                "Keep user-facing responses concise",
                "Follow KISS",
                "Write only the code needed",
                "compelling, concrete reason",
            ] {
                assert!(
                    content.contains(expected),
                    "missing {expected} for {purpose:?}"
                );
            }
        }
    }

    #[test]
    fn one_off_script_guidance_is_generated_for_every_workspace_purpose() {
        let temp = tempfile::tempdir_in("target").unwrap();
        for purpose in [None, Some(WorkspacePurpose::Orchestrator)] {
            let metadata = WorkspaceMetadata {
                name: "demo".into(),
                path: temp.path().display().to_string(),
                purpose,
                ..Default::default()
            };
            write_agents_file(temp.path(), &metadata, None).unwrap();
            let content = fs::read_to_string(temp.path().join("AGENTS.md")).unwrap();
            for expected in [
                "## One-off scripts",
                "user requests a temporary script to run or deploy",
                "`scripts` directory at the workspace root",
                "explicit exception to the active-repository-only editing rule",
                "not permission to modify repositories from an orchestrator",
                "resolved script location is outside all Git worktrees",
                "stop and agree on a safe location with the user",
                "full path, usage, prerequisites, and any deployment risks",
                "Do not delete it during task cleanup",
                "Removing the workspace deletes these scripts",
                "Do not embed secrets or credentials",
                "Reusable scripts intended for ongoing maintenance",
                "except for user-requested one-off scripts as described in One-off scripts",
            ] {
                assert!(
                    content.contains(expected),
                    "missing {expected} for {purpose:?}"
                );
            }
        }
    }
}
