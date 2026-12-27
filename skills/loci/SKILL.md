---
name: loci
description: Discover, reuse, or create LOCI workspaces, relay instructions to their persisted Copilot sessions, and coordinate work across several workspaces. Use for requests to create a workspace, send work to an existing LOCI workspace, or drive tasks in multiple workspaces.
license: MIT
---

# Creating a new LOCI workspace

The `loci.exe` CLI (on `PATH`, e.g. `$HOME\.local\bin\loci.exe`)
manages scoped agent workspaces: a git worktree/branch plus a persisted
Copilot CLI agent session, launched in its own terminal/Neovim window.

## Reusing an existing workspace

Before creating a workspace, check whether the requested workspace or repository
already has one:

```powershell
loci.exe get --detailed --json
```

Select only an explicitly requested workspace name or matching active repository
path from `data`. Warnings identify malformed workspace metadata that was
skipped; valid workspaces remain available. A listed workspace is registered,
but its agent process may or may not currently be running.

For an existing Copilot workspace, read `agent_session_id` and the first active
repository's `path` from `repositories`. If there is no active repository, use
the workspace's `path`. Relay the request from that directory:

```powershell
Set-Location <workspace-or-active-repository-path>
copilot --resume=<agent_session_id> -p "<instruction>" `
  --allow-all-tools --silent
```

If that persisted session has not been started yet, use
`--session-id=<agent_session_id>` for its first invocation. Do not create a
duplicate workspace just to send a request. Exact-session relay is currently
defined only for Copilot; open the recorded workspace session for Claude or
Codex in a separate terminal so the coordinating process remains available:

```powershell
loci.exe open <NAME> --new-window
```

## Steps

1. **Check existing profiles** to see likely repo choices:

   ```powershell
   loci.exe config list
   loci.exe config show
   ```

   Profiles bundle a default set of active/helper repos, agent, yolo, neovim, etc.

2. **Determine the workspace name and repo/profile.** If the user didn't specify:
   - Name: ask for a short kebab-case/task name.
   - Repo/profile: ask which existing profile to use (list them), or whether to
     point at a specific repo via `--active-repo <path>`.
   Use `ask_user` for this — creating a workspace makes a real branch/worktree,
   so don't guess if it's ambiguous.

3. **Create it:**

   ```powershell
   loci.exe new <NAME> --open
   ```

   Common optional flags: `--profile <name>`, `--active-repo <path>`,
   `--branch <name>`, `--description "..."`, `--no-neovim`, `--no-open`.

4. **Confirm creation** — the command prints the path, branch, active/helper repos,
   and launch command. You can also inspect it after the fact:

   ```powershell
   loci.exe get <NAME> --detailed
   ```

## Messaging the new agent's session directly

This is preferred when asked to relay an instruction.

`--open` normally launches a **separate OS process/window** (typically Neovim with
a dev layout running its own `copilot --yolo` session in a terminal split). That
window is not a child/sibling agent visible to `list_agents`/`write_agent` and
can't be controlled from this session.

Instead, when the user wants the new workspace's agent to act on an instruction,
create it **without opening a window** and drive its persisted Copilot session
yourself as a subprocess via the `powershell` tool:

1. Create without opening:

   ```powershell
   loci.exe new <NAME> --no-open
   ```

2. Read its pre-assigned session id and repo path:

   ```powershell
   loci.exe get <NAME> --detailed
   # -> agent_session_id, and repositories[0].path (the active repo checkout)
   ```

3. Send it the instruction by running Copilot non-interactively, pinned to that
   session id, from inside the workspace's repo checkout:

   ```powershell
   cd <repo_path>
   copilot --session-id=<agent_session_id> -p "<instruction>" `
     --allow-all-tools --silent
   ```

   (Use `--session-id=` the first time — it creates the session with that exact
   UUID if it doesn't exist yet. Use `--resume=<agent_session_id>` for subsequent
   messages to the same session.) This was verified working: the CLI executes the
   instruction and prints only the agent's final response with `--silent`.
4. You can continue the conversation later (e.g. from a future turn or a
   different session) the same way, using `--resume=<agent_session_id>`.
5. If the user later opens the workspace normally (`loci.exe open
   <NAME>`), it resumes this same persisted session,
   so the work/context you sent it is preserved.

Note: each `-p` invocation is a blocking subprocess call — use the `powershell`
tool in sync mode (or async if the instruction may run long) and read the output
via `read_powershell`.

## Coordinating multiple workspaces

Use this when the user asks you to drive work in several LOCI workspaces, or to
change a repository that already has its own workspace.

- **Discover first.** Match only workspaces the user named, or whose active
  repository path matches, from `loci.exe get --detailed --json`. Do not infer a
  project or browse outside your own workspace to find one, and do not create a
  duplicate workspace just to deliver a request.
- **Relay changes instead of making them.** Any change to a workspace's
  repository goes to that workspace's own session, or to a new workspace created
  for the task. Read-only inspection, such as `git status`, `git log`, or
  reading files, is fine to do directly.
- **Write complete handoffs.** The receiving session cannot see this
  conversation, so include the task, acceptance criteria, repository, and
  constraints in each instruction.
- **Fan out independent tasks.** Start one relay per workspace as a separate
  async `powershell` call (each running `copilot --resume=<agent_session_id> -p
  ...` from that workspace's directory) instead of waiting on each in turn. Keep
  dependent tasks in order: start one only after the work it depends on is done.
- **Consolidate.** Read every relay's result with `read_powershell`, then give
  the user one report covering what each workspace did, the changes made, and
  any blockers or failures.
- **Do not commit or push** in any workspace without the user's explicit
  approval, and state that constraint in each handoff.
