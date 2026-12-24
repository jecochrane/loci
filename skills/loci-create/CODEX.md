---
name: loci-create
description: Discover, reuse, or create a LOCI workspace for Codex.
license: MIT
---

# Working with LOCI and Codex

Use the `loci` CLI to create and inspect isolated workspaces. Git is
required for repository workspaces, and Codex must be installed and
authenticated before opening an agent session.

## Reuse or create a workspace

Before creating a workspace, inspect existing workspaces:

```sh
loci get --detailed --json
```

Reuse only a workspace whose name or active repository matches the user's
request. If the repository or workspace name is ambiguous, ask before creating
one; workspace creation creates a branch and Git worktree.

Create a workspace for Codex with an explicit repository:

```sh
loci new <NAME> --agent codex --active-repo <PATH> --no-open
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
repositories or metadata. Codex opens its session picker; select the intended
workspace session there. Do not treat the LOCI session ID as a Codex
session ID or assume that the latest Codex session belongs to this workspace.
If you cannot identify the intended session, stop rather than resuming an
unrelated one.

Only make changes in the workspace's active repositories. Follow their own
`AGENTS.md` and contributor guidance, and do not commit or push without explicit
user approval.
