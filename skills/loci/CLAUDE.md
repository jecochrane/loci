---
name: loci
description: Discover, reuse, or create LOCI workspaces for Claude Code, and coordinate work across several workspaces.
license: MIT
---

# Working with LOCI and Claude Code

Use the `loci` CLI to create and inspect isolated workspaces. Git is
required for repository workspaces, and Claude Code must be installed and
authenticated before opening an agent session.

## Reuse or create a workspace

Before creating a workspace, inspect existing workspaces:

```sh
loci get --detailed --json
```

Reuse only a workspace whose name or active repository matches the user's
request. If the repository or workspace name is ambiguous, ask before creating
one; workspace creation creates a branch and Git worktree.

Create a workspace for Claude Code with an explicit repository:

```sh
loci new <NAME> --agent claude --active-repo <PATH> --no-open
```

Use `--profile NAME` when the user selected a creation profile, or
`--no-profile` to avoid personal profile defaults. Add `--open` only when the
user wants the session launched immediately. Helpers are read-only references.

## Open and continue work

Inspect the workspace before opening it:

```sh
loci get <NAME> --detailed
loci open <NAME>
```

`open` uses the session command recorded by LOCI and does not update
repositories or metadata. Do not assume the session is running merely because
the workspace exists. If `open` cannot resume it, report the error rather than
creating a duplicate workspace or selecting another session.

Only make changes in the workspace's active repositories. Follow their own
`AGENTS.md` and contributor guidance, and do not commit or push without explicit
user approval.

## Coordinating multiple workspaces

Use this when the user asks you to drive work in several LOCI workspaces, or to
change a repository that already has its own workspace.

- **Discover first.** Match only workspaces the user named, or whose active
  repository path matches, from `loci get --detailed --json`. Do not create a
  duplicate workspace just to deliver a request.
- **Relay changes instead of making them.** Any change to a workspace's
  repository belongs in that workspace's own session, or in a new workspace
  created for the task. Read-only inspection, such as `git status`, `git log`,
  or reading files, is fine to do directly.
- **Hand off explicitly.** LOCI cannot send messages into another Claude Code
  session. Open each workspace with `loci open <NAME> --new-window` and give the
  user a complete handoff to paste into it: the task, acceptance criteria,
  repository, and constraints.
- **Order and consolidate.** Start dependent tasks only after the work they
  depend on is done. When the user reports results, combine them into one
  summary of what each workspace did, the changes made, and any blockers.
- **Do not commit or push** in any workspace without the user's explicit
  approval, and state that constraint in each handoff.
