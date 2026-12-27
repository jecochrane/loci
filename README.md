# LOCI

**LOCI — Lifecycle Operations for Context Isolation** (pronounced *LOH-kee*,
Latin for "places").

LOCI creates and manages isolated workspaces for coding agents,
including Git worktrees, optional reference repositories, and editor and terminal
integrations.

## Installation

Install the latest release into `~/.local/bin`:

```powershell
# Windows (PowerShell 5.1 or 7)
irm https://raw.githubusercontent.com/jecochrane/loci/main/install.ps1 | iex
```

```sh
# macOS and Linux
curl -LsSf https://raw.githubusercontent.com/jecochrane/loci/main/install.sh | sh
```

Then open a new terminal and run `loci --version`. Releases are available for
Windows x64, Linux x64, and macOS (Intel and Apple silicon); Windows on ARM
uses the x64 build through emulation.

The installer downloads the release archive and `SHA256SUMS`, verifies the
archive, and installs `loci`. Run it again at any time to upgrade to the latest
release; it replaces `loci` only when the release differs from the installed
copy.

### PATH

The installer adds the install directory to `PATH` when it is not already on
it, then asks you to open a new terminal:

- **Windows:** appends it to your user `PATH` (preserving existing entries,
  including `%VARIABLE%` references) and to the current session.
- **macOS and Linux:** appends `export PATH="<dir>:$PATH"` to the profile for
  your `$SHELL`: `~/.zshrc` for zsh, `~/.bashrc` for bash (`~/.bash_profile` on
  macOS), `~/.config/fish/config.fish` for fish (as `fish_add_path`), otherwise
  `~/.profile`. The line is marked `# Added by the LOCI installer` and is not
  added twice.

Pass `-NoModifyPath` / `--no-modify-path` to leave `PATH` alone; the installer
then only warns when the directory is missing from it. `install.ps1` on macOS
and Linux never edits shell profiles; use `install.sh` there.

### Installer options

| `install.ps1` | `install.sh` | Effect |
|---|---|---|
| `-Version X.Y.Z` | `--version X.Y.Z` | Install this release instead of the latest. |
| `-BinDir DIR` | `--bin-dir DIR` | Install `loci` into `DIR` instead of `~/.local/bin`. |
| `-WithNvim` | `--with-nvim` | Also install the [LOCI Neovim configuration](https://github.com/jecochrane/nvim-config) with `git clone`. Requires Git and Neovim 0.11.2 or newer. |
| `-ConfigDir DIR` | `--config-dir DIR` | Install the Neovim configuration into `DIR` instead of Neovim's default (see below). |
| `-ReplaceConfig` | `--replace-config` | Rename an existing Neovim configuration to `<dir>.backup-<timestamp>` and replace it. Without this, an existing configuration stops the install before anything changes. |
| `-NoModifyPath` | `--no-modify-path` | Do not add the install directory to `PATH`. |

Neovim's default configuration directory is `$XDG_CONFIG_HOME/nvim` when
`XDG_CONFIG_HOME` is set, otherwise `%LOCALAPPDATA%\nvim` on Windows and
`~/.config/nvim` elsewhere. `NVIM_APPNAME` replaces `nvim`.

`irm ... | iex` cannot pass options, so on Windows load the script as a script
block instead. For example, to also install the Neovim configuration:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jecochrane/loci/main/install.ps1))) -WithNvim
```

```sh
curl -LsSf https://raw.githubusercontent.com/jecochrane/loci/main/install.sh | sh -s -- --with-nvim
```

`install.sh` needs a POSIX shell, `curl` or `wget`, and `sha256sum` or
`shasum`.

### Review before running

To read the script before running it, download it first:

```powershell
irm https://raw.githubusercontent.com/jecochrane/loci/main/install.ps1 -OutFile install.ps1
notepad install.ps1
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

```sh
curl -LsSfo install.sh https://raw.githubusercontent.com/jecochrane/loci/main/install.sh
less install.sh
sh install.sh
```

Add any options to the last command.

### Manual installation

Open the [Releases](https://github.com/jecochrane/loci/releases) page, select
a release, and download the archive for your platform and `SHA256SUMS`. On
Windows AMD64, the archive ends in `windows_amd64.zip`. Check its SHA-256
against its matching line in `SHA256SUMS` before extracting:

```powershell
Get-FileHash .\loci_1.2.3_windows_amd64.zip -Algorithm SHA256
Get-Content .\SHA256SUMS
```

Compare the hashes, extract the archive, and place `loci.exe` in a
directory on your `PATH`, such as `$HOME\.local\bin`. Stop any running copy
before replacing it, then run `loci --version` to confirm the
installation. On Linux and macOS, choose the matching `linux_amd64`,
`darwin_amd64`, or `darwin_arm64` archive, verify it with `sha256sum` or
`shasum -a 256`, and extract the binary into a directory on your `PATH`.

### Uninstalling

Delete `loci` (`loci.exe` on Windows) from the install directory, and the
Neovim configuration directory if you installed it. Remove the install
directory from your user `PATH` (Windows: **Edit environment variables for
your account**) or delete the `# Added by the LOCI installer` lines from your
shell profile. Workspaces created with LOCI stay on disk; remove them with
`loci remove` first if you no longer need them.

## Get started

Git is required for repository workspaces; launching an agent also requires its
executable and authentication. After [installing](#installation), create a
first workspace without repositories, personal profile defaults, or terminal
settings changes, then inspect it:

```text
loci new scratch --no-active-repos --no-profile --no-terminal-profile
loci get scratch
loci remove scratch --dry-run
```

Choose a name that is not already in use. The dry run previews deletion; omit
`--dry-run` only when ready to remove the workspace and its contents. To work
with repositories, pass `--active-repo PATH`; see `loci new --help`
and [workspaces without active repositories](#workspaces-without-active-repositories).
Creation profiles can supply defaults: explicitly supplied repository lists add
to the profile lists, while other explicit options override profile settings.

## Rust platform end-to-end tests

`cargo test --all-targets` runs fixture-only lifecycle, helper, profile,
persistent-session, Neovim, VS Code, human-output, and JSON-output coverage.
VS Code platform profiles are exercised by selecting each target platform
without changing the host settings. Windows Terminal tests are compiled only
on Windows because that integration is Windows-specific. Helper junction
creation is skipped on Windows CI when symlink privileges are unavailable;
copy mode remains covered there.

Terminal profiles are enabled by default for `new` and `update`: on Windows the
first existing standard Windows Terminal `settings.json` is updated, while the
workspace-local VS Code profile is written when applicable. If Windows Terminal
is unavailable, Rust warns and continues. `--no-terminal-profile` disables both
Windows Terminal and VS Code profile generation; this is the recommended option
for isolated or headless invocations.

Tests inject `LOCI_WINDOWS_TERMINAL_SETTINGS` with a temporary fixture
settings file. This override keeps test runs away from the user's real
Windows Terminal settings; do not replace it with a real settings path.

New active worktrees fetch `origin` by default. Rust uses an existing local
branch when present, otherwise a matching `origin/<branch>`, `origin/HEAD`, or
`origin/main` base. Use `--base-ref REF` to select a specific commit or
`--no-fetch` for offline/local-only creation.

You can switch branches inside a workspace worktree with ordinary Git
commands. LOCI identifies its worktrees by their Git registration, not by the
checked-out branch. The workspace branch recorded at creation is still used for
repositories added later, and `get --detailed` shows each repository's current
branch.

Use `--model MODEL` with a Copilot workspace launch to persist the requested
model in workspace metadata and add `--model MODEL` to the generated command.

Use `loci get --orphaned` for a read-only report of stale Windows
Terminal profiles and Git worktree registrations.

## Inspecting workspaces

Help groups options by purpose, with long names alphabetized within each section,
across commands and nested subcommands. Run `loci COMMAND -h` for
common options or `loci COMMAND --help` for all options.
For `new` and `update`, short help omits specialist session IDs/names, command
templates, custom Neovim layout scripts, and terminal appearance settings.
These remain available in full help, shell completions, and existing commands;
no option names or defaults have changed.

`new`, `update`, and `remove` print progress to stderr before slow work begins,
including preflight and removal dry runs. Long-running phases report activity
every five seconds; recursive scans, helper copies, hashing, and file deletion
report observed entry counts, not percentages. Interactive terminals use cyan
for phases, dim text for activity/counts, green for successful results, yellow
for warnings, and red for errors. Set `NO_COLOR=1` to disable colors. Redirected
output stays plain text, with no spinners or terminal control sequences.

Use `--quiet` on these commands to suppress only progress. Warnings, errors,
confirmation prompts, removal plans, and final results remain visible. Progress
pauses before confirmation prompts and is automatically disabled with `--json`;
stdout results and JSON envelopes are unchanged.

`loci get` prints a human-readable inventory table by default:

```text
Name    | Branch  | Active | Helpers | Agent   | Updated              | Path
--------+---------+--------+---------+---------+----------------------+-------------------
control | control | 0      | 0       | copilot | 2026-09-14T00:00:00Z | C:\work\control
```

Use `loci get NAME` for labeled workspace, repository, agent, and
integration sections. Add `--detailed` for repository dirty/unpushed status and
computed integration details. Human output is intended for reading, not
parsing; scripts should use `--json`, whose response envelope and workspace
data remain stable.

## Workspace metadata across upgrades

Ordinary upgrades do not require workspace recreation or manual JSON edits.
Known older workspace metadata is normalized in memory and saved only by a
successful metadata-changing operation, such as `update`. Inspecting a workspace
does not rewrite its metadata. Session identities and unknown settings are
preserved.

Compatible newer metadata can also be read and updated without downgrading its
schema version. A newer format that declares an unsupported `min_reader_version`
requires upgrading LOCI before metadata-driven operations.

Legacy worktree ownership is recovered from verified Git registrations and
helper links, including early schema-v9 workspaces with empty ownership records
and no generated-file fingerprints. Old copied helpers without a recorded source
remain inspectable, but cannot safely be updated automatically; the error identifies the helper
without changing its contents or metadata. Other safety checks still apply.
These compatibility rules cover workspace metadata, not profile configuration
or persistent-session marker formats.

## Workspaces without active repositories

To create a workspace without active repositories:

`loci new scratch --no-active-repos`

This ignores active repositories from the selected creation profile; helpers and
other profile settings still apply. Add `--no-profile` to bypass profile defaults
entirely. You can add active repositories later with `update --add-active-repo`.

## Portable orchestrator workspaces

Use the built-in preset without a profile file or personal dotfiles:

```text
loci new control --preset orchestrator
loci new control --preset orchestrator --agent claude
loci new control --preset orchestrator --agent codex --open
```

The preset starts without repositories, selects Copilot by default, enables
persistent sessions, and generates coordination guidance. It bypasses personal
profile configuration. Explicit CLI options override defaults, including
`--active-repo`, `--helper-repo`, and `--no-persist-agent-session`.
It does not automatically launch an agent unless `--open` is supplied, and does
not enable permission bypass. Agent executables and authentication are still
required to launch them.

The generated guidance keeps the core coordination rules: discover existing
workspaces before creating one, relay changes to each workspace's own session
instead of editing its repository, and never commit or push without approval.
The step-by-step relay, fan-out, and handoff procedures live in the `loci`
agent skill, so install it for the orchestrator's agent (see
[Install the agent skill](#install-the-agent-skill)). Any session with the skill
installed can coordinate workspaces; the preset is an optional dedicated control
session.

Reopen an existing workspace without fetching, reconciling, or rewriting it:

```text
loci open control
loci open control --no-neovim
loci open control --new-window
```

`open` runs the recorded effective command in the current terminal and
workspace directory by default. `--no-neovim` bypasses the recorded Neovim
wrapper for that invocation only while preserving the underlying
persistent-session command. Use `--new-window` to launch a separate terminal
with automatic platform selection, or `--terminal` to require a supported
backend and implicitly select a new window. Because current-terminal commands
inherit stdout, `open --json` also implicitly uses a new window, preserving the
machine-readable output contract.

Copilot and Claude use their existing session-ID-based launch configuration.
Codex opens its session picker with `codex resume` on subsequent launches rather
than silently choosing the latest session. Codex does not currently let
LOCI assign its session ID before the first launch, so its generated
ID cannot safely be substituted for a Codex session ID; select the intended
session in Codex.
Generated `AGENTS.md` contains the workspace instructions, including guidance to
keep responses concise, favor simple and minimal code, and plan cohesive,
independently mergeable PRs with explicit dependencies and clear review
boundaries. It also permits user-requested one-off run or deployment scripts in
the workspace-root `scripts` directory after verifying the location is outside
Git worktrees. These scripts are retained for the user during agent task cleanup,
but are deleted when the workspace is removed. Claude workspaces also receive a managed `CLAUDE.md` that imports it.
Edited or unowned instruction files are preserved with a warning instead of
being overwritten.

## Install the agent skill

The binary bundles agent-specific variants of the `loci` skill, which teaches
agents to discover, reuse, and create LOCI workspaces and to coordinate work
across several of them.
The Copilot variant retains Windows-specific workspace creation and
Copilot-session relay instructions, including fanning out tasks to several
sessions at once; Claude Code and Codex receive separate, agent-aware guidance
that hands work off by opening each workspace. Installation is explicit and offline:

```text
loci skills install --agent copilot
loci skills install --agent claude
loci skills install --agent codex
loci skills install --all
```

| Agent | Personal skill directory |
| --- | --- |
| Copilot | `~\.copilot\skills\loci` |
| Claude Code | `~\.claude\skills\loci` |
| Codex | `~\.agents\skills\loci` |

These are home-relative paths; Unix uses its native path separators. Each
agent receives instructions tailored to its CLI and session behavior. Copilot
also discovers the shared `.agents` directory, so `--all` can expose duplicate
copies to Copilot.
Choose one agent when only that integration is needed.

Identical content is left unchanged. Existing different content is preserved
unless you explicitly pass `--force`; unrelated files are never replaced.
After upgrading LOCI, rerun installation to update the skill, reviewing
any local changes before using `--force`. Creating a workspace or initializing
configuration does not install skills. Reopen the agent session if it has not
discovered the installed skill.

Before 1.0.2 the skill was named `loci-create`. When installation finds a
`loci-create` skill directory for a selected agent, it warns but does not
delete it, because it may contain your changes; delete it yourself so agents
do not load the skill twice.

For manual distribution, copy the checked-in `skills\loci`
folder into the appropriate skill directory. No separate dotfiles repository,
source checkout, or network is needed when installing from the binary.

## Local installation

To build and install the current source tree into `$HOME\.local\bin`:

`pwsh ./install-from-source.ps1`

Pass `-Root PATH` to install into a different Cargo root. The script uses
`cargo install --locked --force`, so the installed executable is replaced
from the current source tree.

## Ownership and cleanup

LOCI serializes workspace mutations, persistent-session launches,
skill installation, and managed integration-settings updates with operating
system file locks. Locks are keyed by resource identity and stored under the
user cache directory, not beside workspace or settings files. Waits time out
after 30 seconds with a diagnostic; operating-system locks are released when
their process exits, so leftover lock files do not indicate a stale lock and
must not be deleted while LOCI may be running. Locks coordinate
LOCI processes only, not editors or other programs that modify the
same settings files.

Use `loci update NAME --dry-run` to preview repository and metadata
changes without fetching or writing workspace, Git, or integration settings.
The preview reports requested changes; it is not a guarantee that every later
write-time check will succeed.

Deleting a workspace folder outside LOCI can leave its profile behind
because Windows Terminal settings live outside the workspace and the normal
remove operation was bypassed. If the workspace name is known, `remove` still
cleans its owned profile. Cleanup is explicit and never runs during startup
or tests. Review orphaned integrations without changing settings:

`loci get --orphaned --work-root PATH --code-root PATH`

The orphan report also lists candidate stale or unverified workspace-local
VS Code profiles. It is read-only; review these candidates manually because
custom profiles can share LOCI-style names.

Remove a reviewed workspace by its workspace name, not its terminal profile name:

`loci remove demo --work-root PATH --code-root PATH`

`remove` deletes **all contents of the selected workspace directory**, then the
empty directory itself. This includes files LOCI did not create,
edited guidance, copied helpers, local `.vscode` settings, repositories, and
`.loci` runtime files. Clean standalone repositories are deleted too,
including their local Git history. Missing, stale, or malformed workspace
metadata does not prevent removal.

Before making changes, removal inventories the actual directory contents and
discovers nested repositories, linked worktrees, and initialized submodules.
Use `--dry-run` to print this plan, including dirty repositories, user or
unverified workspace content, external
settings edits, linked worktrees, and branch decisions, without changing files,
settings, Git state, or remotes. Normal removal scans the workspace once;
confirmation and execution use that initial inventory and Git status. Changes
made afterward, including during confirmation or settings cleanup, may be deleted
without another warning. Stop workspace processes before removal. Boundary,
Git registration/lock, external-settings, and recovery checks remain in place;
recovery retries may recheck Git status. If a repository or initialized submodule
contains staged or unstaged changes, untracked or ignored files, or the workspace
contains user or unverified non-repository content, interactive removal warns
and asks for confirmation, defaulting to **No**. Declining changes nothing.
JSON/non-interactive removal refuses unless `--force` explicitly authorizes
discarding that content. Missing or invalid metadata makes ownership uncertain,
so such content is treated conservatively. An inability to determine Git status
is an error, not a clean result.

External source repositories are not deleted. Links and junctions inside the
workspace are removed without traversing their targets. Unsafe roots, Git locks,
and layouts whose removal would damage external checkouts still block removal;
`--force` does not bypass those safeguards.

Workspace-specific Windows Terminal profiles/default references are also cleaned.
External settings are preflighted before confirmation, and rollback avoids
overwriting concurrent edits. Unrelated external profiles/settings, shared
creation profiles, installed skills, and global agent history remain untouched.
Recovery evidence survives incomplete deletion or finalization; resolve the
reported error and rerun `remove`. Some partially deleted repository contents
cannot be rechecked and require `--force` on retry.

Local workspace branches are deleted by default only when their tip is proven
merged into the base ref recorded when the workspace was created. Squash merges
are also recognized when a conflict-free trial merge would leave that base's
contents unchanged (requires Git 2.38 or newer for this additional check).
An unmerged branch or a branch whose base is unknown is preserved with a warning;
`--no-delete-branch` preserves all local branches. Remote branches are never
deleted implicitly. `--delete-remote-branch` requests deletion of the tracked
remote workspace branch, but only after fetching and proving that its tip is
also merged into the recorded base. `--force` never bypasses branch safety.
If a worktree has been switched off the recorded workspace branch, or
detached, LOCI preserves its branches and reports why.

`Removed` means the directory and selected settings are gone. `Not found` means
neither the workspace nor removable resources remain. Close running workspace
agents/editors first so they cannot recreate files. Create/update retain their
ownership checks and preservation of edited generated files.

Workspace discovery requires valid LOCI metadata. Unfiltered listing
skips ordinary folders and invalid/unsupported metadata, returning a warning for
each invalid workspace while continuing to list valid ones. A named lookup still
fails when that workspace's metadata is invalid. There is no automatic
legacy-format migration.

Helper mode cannot be changed while existing helpers are retained. Deliberately
remove and re-add the affected helpers after preserving any edits instead of
silently converting copies into live links.

Failed mutations attempt to restore transaction-owned changes. If restoration or
cleanup fails, retain the reported recovery paths and resolve the error before
retrying; do not delete staging directories containing unrecovered data.

## Release packaging

`pwsh ./build.ps1` builds target-specific release archives for Windows,
Linux, and macOS, and writes `dist/SHA256SUMS`. Both packaging scripts read the
package version from `Cargo.toml` via Cargo unless `-Version` is supplied.
Targets use `windows/amd64`, `linux/amd64`, `darwin/amd64`, and `darwin/arm64`;
use `-Targets` to build a subset. `verify-dist.ps1 -SmokeTest` validates
checksums and archive contents, and runs the extracted host binary.

Builds preserve unrelated archives and record generated outputs and their hashes
in `.loci-release-ownership.json` in the output directory. An existing
`SHA256SUMS` or matching archive is replaced only when the record and file hash
establish that it is unchanged managed output. If the record is missing or the
file was modified, use a fresh output directory or move the conflicting file
aside. Older builds without an ownership record are treated as unowned.

## Publishing a GitHub Release

1. Bump the package version in `Cargo.toml`, run `cargo check` to refresh
   `Cargo.lock`, and merge both changes to `main`.
2. From the merged commit, create and push a matching version tag, for example
   `git tag v1.2.3` followed by `git push origin v1.2.3`. The tag must be `v`
   followed by the exact Cargo package version or CI fails.
3. CI validates the tagged commit, builds and smoke-tests all four archives,
   verifies their checksums, and creates a **draft** GitHub Release with
   generated notes and a combined `SHA256SUMS`. Review its version, notes,
   archives, and checksums, then publish it on GitHub. Versions with a
   prerelease suffix are marked as prereleases.

Normal `main` and pull request builds do not create releases. If draft creation
fails or a release already exists for the tag, inspect the release and workflow
run before retrying; do not overwrite a published release. A draft is not
available to other desktops as the latest published release.
