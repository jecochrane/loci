# CLI contract

The Rust CLI uses kebab-case options. Repeated repository options append values
and may also accept multiple values in one occurrence.

The executable entry point is `loci`.

## Help

Public commands and nested subcommands group options by purpose, alphabetizing
long names within each section. Relevant sections appear in this order:
Workspace, Repositories, Profiles, Git, Agent, Integrations, Configuration,
and Output. Positional arguments and built-in help/version options retain their
standard Arguments/Options sections.

`-h` shows common options; `--help` lists all options. On `new` and `update`,
short help omits `--agent-session-id`, `--agent-session-name`,
`--start-command-template`, `--resume-command-template`,
`--neovim-layout-script`, `--icon`, `--tab-color`, `--allow-app-title`, and
`--no-allow-app-title`, and directs users to full help. These options remain
accepted and included in completions. Names, defaults, conflicts, profile
override semantics, and JSON output are unchanged. The internal `session-launch`
command remains hidden.

## Lifecycle progress

`new`, `update`, and `remove` accept `--quiet` to suppress progress only.
Without `--quiet` or `--json`, these commands emit immediate plain-text phase
lines on stderr, even when redirected. Interactive terminals may color phases
cyan and activity/counts dim; success headings are green, warnings yellow, and
errors red. Nonempty `NO_COLOR` disables colors. Each stream is detected
independently; redirected streams remain plain, even with `CLICOLOR_FORCE`.
Color never replaces descriptive text. Long phases emit at most one periodic
activity line every five seconds. Recursive scans, helper copies, hashing, and
deletion report observed entry counts without pre-counting or percentages.
Git output remains captured; blocked Git calls receive activity messages, not
raw subprocess streams.

Preflight, removal dry runs, rollback, and interrupted-removal recovery also
report activity. Progress stops before confirmation prompts and final results.
`--quiet` does not suppress warnings, errors, prompts, removal plans, or final
output. `--json` disables all progress on both streams and preserves the
existing response envelope and error/warning contract. Progress is not a
machine-readable interface and does not change persisted metadata or recovery
formats. Library lifecycle calls remain silent unless given a progress reporter.

## Options

Common options include:
`--work-root`, `--code-root`, `--branch`, `--base-ref`, `--helper-mode`,
`--launch-command`, `--agent`, `--agency`, `--yolo`, `--shell`,
`--persist-agent-session`, `--no-persist-agent-session`, `--agent-session-id`,
`--agent-session-name`, `--resume-command-template`, `--start-command-template`,
`--neovim`, `--no-neovim`, `--neovim-layout-script`, `--allow-app-title`,
`--description`, `--work-item`, `--no-agents-file`, and `--no-fetch`.

`new` additionally supports `--active-repo`, `--no-active-repos`, `--helper-repo`, `--prune-helpers`,
`--icon`, `--tab-color`, `--no-terminal-profile`, and `--open`.

`new --no-active-repos` explicitly creates a workspace without active repositories,
including when a selected profile supplies active repositories. Helper repositories,
guidance, terminal profiles, and agent launch settings still apply. It conflicts
with an explicit `--active-repo` and never removes active repositories from an
existing workspace. Without this flag or a preset allowing empty creation, initial creation still requires an active
repository. Active repositories can be added later using `update --add-active-repo`.

Terminal profiles are enabled by default. `--no-terminal-profile` disables both
the Windows Terminal `LOCI: NAME` profile and the workspace-local VS Code terminal
profile. On Windows, the client updates the first existing standard Windows
Terminal settings file; if none is available, it warns and continues. Tests
must use a temporary settings fixture (Rust uses the
`LOCI_WINDOWS_TERMINAL_SETTINGS` override) or
`--no-terminal-profile`, never the user's real settings file.

`--open` launches a newly created workspace's configured launch command in a
separate interactive terminal. `loci open NAME` instead runs an
existing workspace's command in the current terminal and workspace directory by
default. It validates workspace boundaries, recorded metadata and repositories,
and pending destructive recovery, but does not fetch, reconcile, apply
profiles, regenerate guidance, or write metadata.

`open` accepts `--work-root`, `--code-root`, `--json`, `--no-neovim`, and
`--new-window`. `--new-window` preserves separate-terminal launching with
automatic platform selection. `--terminal` selects a backend and implicitly
opens a new window. Terminal values are `auto`, `windows-terminal`,
`terminal-app`, `xdg-terminal-exec`, `x-terminal-emulator`, `gnome-terminal`,
`konsole`, `xfce4-terminal`, and `xterm`. Explicit choices are strict and
platform-aware. `auto` retains the existing platform behavior and Linux
fallback ordering.

By default `open` runs the recorded effective command synchronously with
inherited stdin, stdout, and stderr. The parent shell's directory is unchanged
after the command exits. `--no-neovim`
recomputes the underlying agent/persistent-session command from metadata for
that invocation only; it does not change metadata or Neovim files. With no
underlying command, it opens an interactive child shell. Successful `--json`
launches implicitly use a new window because current-terminal child output
would corrupt the JSON envelope.

On Windows, launching opens the `LOCI: NAME`
Windows Terminal profile (or the workspace directory in Windows Terminal when
no profile was created). On macOS, it writes a
`.loci/launch-macos-terminal.sh` launcher script that `cd`s into the
workspace and execs the effective launch command (or an interactive `zsh`
fallback when no launch command is configured), then opens it with
`open -a Terminal`. On Linux, it writes an equivalent
`.loci/launch-linux-terminal.sh` script and runs it via
`xdg-terminal-exec`, falling back through `x-terminal-emulator`,
`gnome-terminal`, `konsole`, `xfce4-terminal`, and `xterm`; if none are
available, `--open` fails with an error naming the generated script path so it
can be run manually.

macOS/Linux launcher scripts are the only files `open` may create or refresh.
Existing exact desired bytes are reused. Replacement is allowed only when the
current file matches its recorded LOCI fingerprint; redirects,
unowned files, and user edits are preserved. Launch errors include the exact
manual command or launcher path. JSON success uses command `open` and reports
the workspace name/path, selected terminal, Neovim state, and effective command.

## Creation profiles

Profiles affect only `loci new`. `--profile NAME` selects an exact,
case-sensitive profile name, `--config PATH` selects an explicit profile
document, and `--no-profile` bypasses profile discovery and validation.

The configuration path precedence is explicit path, non-empty
`LOCI_CONFIG`, then the platform user configuration directory plus
`LOCI/profiles.json`. Clients never search a repository or workspace
for implicit profile files. See `profiles.md` for platform paths and complete
selection rules.

`--preset orchestrator` selects embedded defaults without reading any profile
configuration. It conflicts with `--profile` and `--config`; `--no-profile` is
redundant but valid. It defaults to no repositories, Copilot, persistent sessions,
and generated orchestrator guidance, with no automatic launch or permission
bypass. Use `--agent claude` or `--agent codex` for another agent; explicit CLI
options override preset defaults. See `profiles.md` for complete preset semantics.

## Skill installation

`loci skills install` requires exactly one of
`--agent copilot|claude|codex` or `--all`. It also accepts `--force` and `--json`.
The instruction-only `loci` skill is embedded in the binary;
installation does not download resources or require an installed agent.
Copilot, Claude Code, and Codex each receive tailored instructions; Codex
instructions explicitly note that its session ID cannot currently be pinned by
LOCI at creation time.

The personal roots are `~/.copilot/skills` for Copilot, `~/.claude/skills` for
Claude Code, and `~/.agents/skills` for Codex. The destination within each root
is `loci/SKILL.md`. Paths use native separators on each host.
A `loci-create` directory (the skill's name before 1.0.2) in a selected root
adds a warning and is never modified or removed.
Copilot can discover both its own and the shared `.agents` root; installing for
all agents can expose both Copilot's own skill and the Codex-targeted skill.
Installation resolves the home from `USERPROFILE` on Windows or `HOME` on Unix,
falling back to the platform home directory only when that variable is absent.
An explicitly empty or relative home is rejected, not silently ignored.

Existing identical content succeeds unchanged. Existing different content is a
conflict unless `--force` is explicit. Unrelated files are preserved even with
force. Unsafe links, invalid destinations, and write errors fail
explicitly. Multi-target installation preflights all destinations and rolls back
written files after failure; incomplete rollback is reported rather than hidden.
New workspace creation and `config init` never install skills implicitly.

JSON uses the standard envelope with command `skills.install` and per-agent
installation results in a `data` array. Each result contains `agent`
(`copilot`, `claude`, or `codex`), the absolute `destination` file path, and
`status` (`installed`, `unchanged`, or `updated`).

Invalid arguments or home directory return exit 2 / `invalid_arguments`.
Differing installed content returns exit 2 / `skill_conflict`. Unsafe targets
return exit 6 / `unsafe_skill_path`; filesystem failures return exit 6 /
`skill_install_failed`. Incomplete rollback returns exit 7 / `partial_cleanup`
with affected paths in the diagnostic. Failures never emit a success envelope.
Empty directories can remain after failed installation;
they do not authorize replacing unrelated content.
Installation retains atomic writes and rollback handling. It serializes
LOCI installations by destination using operating-system file locks
stored in the user cache; user edits made by other programs are not coordinated.

Workspace mutations, persistent-session launches, managed integration-settings
updates, and skill installations use resource-identity locks in the user cache.
Locks wait up to 30 seconds; OS locks are released if a process exits, and
persistent lock files are not stale-lock indicators. These locks coordinate
LOCI processes only, not external editors or tools.

## Configuration management

The Rust CLI provides configuration-management commands for creating and
editing the profile document without manual JSON editing:

| Command | Purpose |
| --- | --- |
| `loci config init` | Create an initial `default` profile; refuses to overwrite unless forced |
| `loci config add [NAME]` | Add a new named profile via the same guided prompts as `init`, without replacing existing profiles |
| `loci config show` | Display the resolved configuration document |
| `loci config list` | List named profiles and the selected default |
| `loci config path` | Print the configuration path selected by discovery |
| `loci config validate` | Strictly validate the selected document |
| `loci config set KEY VALUE` | Update a document or named-profile value |
| `loci config reset` | Remove the selected configuration after confirmation or `--force` |

`config set` supports document-level keys such as `default_profile` and named
profile paths such as `profiles.copilot.agent`. Mutations validate both the
existing and resulting documents and are written atomically. `config init`
does not replace an existing file, and `config reset` never removes
workspaces.

`config add` creates the configuration file if it does not exist yet (the
first profile added becomes the default) and otherwise loads and preserves
the existing document. It prompts interactively for the profile name (when
`NAME` is omitted) and fields using the same prompts as `config init`, then
inserts the result as a new profile. It refuses to replace an existing
profile name unless `--force` is given, and never clears unrelated profiles.
`--set-default` makes the added profile the document's `default_profile`; the
first profile ever added is always made the default automatically. In
`--json` mode, or when stdin/stdout are not a terminal, prompts are skipped
and the profile is added with no fields set (an explicit `NAME` is then
required), leaving `config set` to populate values afterward.


Repeated `--active-repo`/`--helper-repo` values are additive with profile
repositories. Profile values come first, explicit values follow, and stable
case-insensitive de-duplication is applied. Explicit scalar options override
the profile, which overrides existing built-in defaults.

CLI Boolean profile overrides have positive and negative forms:

- `--prune-helpers` / `--no-prune-helpers`;
- `--agency` / `--no-agency`;
- `--yolo` / `--no-yolo`;
- `--persist-agent-session` / `--no-persist-agent-session`;
- `--neovim` / `--no-neovim`;
- `--allow-app-title` / `--no-allow-app-title`;
- `--terminal-profile` / `--no-terminal-profile`;
- `--agents-file` / `--no-agents-file`;
- `--fetch` / `--no-fetch`;
- `--open` / `--no-open`.

An omitted switch does not override a profile.

Malformed or unsupported configuration, unknown properties, missing explicit
paths, missing selected/default profiles, and post-merge validation failures
are usage/configuration failures with exit code 2. `--no-profile`
must avoid reading even a malformed discovered file.

`update` additionally supports `--add-active-repo`, `--remove-active-repo`,
`--add-helper-repo`, `--remove-helper-repo`, `--icon`, `--tab-color`, `--force`,
`--delete-branch`, and `--dry-run`.

`get` supports `--detailed`, `--orphaned`, and `--code-root` (used for stale
worktree discovery). `remove` supports
`--prune-worktrees-in`, `--delete-branch`/`--no-delete-branch`,
`--delete-remote-branch`, `--dry-run`, and `--force`.

`update --dry-run` performs read-only workspace and repository preflight and
reports requested repository and metadata changes. It never fetches or writes
workspace, Git, or integration settings. Its preview is advisory: validations
that require executing generated-file writes are deferred until a normal
update.

`get --orphaned` remains read-only. In addition to stale Windows Terminal
profiles and Git worktrees, it reports candidate stale or unverified VS Code
profiles found in workspace-local settings. These are review candidates, not
proof of ownership, and are never removed by the report.

Without `--json`, unnamed `get` renders a workspace inventory table with name,
branch, active/helper repository counts, agent, last-updated value, and path.
Named `get` renders labeled workspace, repository, agent/launch, and integration
sections. `--detailed` adds repository dirty/unpushed state and computed
guidance/terminal-profile details; for an unnamed request it follows the
inventory with one detailed block per workspace. Missing values use `-`, an
empty inventory reports `No workspaces found.`, and warnings remain on stderr.
Human output is not a parsing contract. `--json` retains the standard envelope
and existing named, unnamed, and detailed data shapes.

Workspace recognition requires metadata. Unfiltered `get` skips ordinary folders
without metadata and skips malformed, unsafe, or unsupported workspace metadata
with a warning so one stale entry cannot hide valid workspaces. It never guesses
legacy metadata. Named `get` still reports that workspace's metadata error;
named `get` and `update` return `workspace_not_found` when metadata is missing.
Named `open` uses the same `workspace_not_found` classification.

Omitted update appearance options preserve the workspace's icon, tab color, and
application-title preference. Terminal integration updates preserve unmanaged
profile fields and do not identify ownership solely by display name.

Changing helper mode while retaining existing helpers is rejected. Remove and
re-add the affected helpers deliberately; a mode-only update never silently
changes metadata without changing the helper representation.

`remove` deletes each active repository's workspace branch by default; pass
`--no-delete-branch` to keep it instead. Automatic deletion requires proof that
the branch tip is merged into the base ref recorded for that repository during
workspace creation. Squash merges also qualify when a conflict-free trial merge
would leave the base tree unchanged; divergent branches with empty net changes
do not qualify on content alone. This additional check requires Git 2.38 or newer;
errors preserve the branch and are reported. Trial merge objects use temporary
storage, including during dry-run, without changing repository objects or refs.
Custom merge drivers are disabled for this proof so they cannot discard changes
or introduce side effects.
Unmerged branches and branches with unknown or unresolvable
bases are preserved with a reason. `--delete-remote-branch` additionally
requests deletion of the tracked remote workspace branch; it fetches and
revalidates the remote tip during execution and deletes it only when merged into
the same base. It conflicts with `--no-delete-branch`. `--force` only authorizes
discarding dirty workspace content and never bypasses local or remote branch
safety. `update` branch cleanup remains opt-in and retains its existing policy.

Workspace ownership of an active worktree is established by its Git
registration and administration, not by the branch it has checked out, so
switching branches inside a worktree does not block `update` or `remove`.
The recorded workspace branch is used for newly added worktrees. Branch
cleanup (`remove`, and `update --remove-active-repo --delete-branch`) only
considers the recorded branch while it is still checked out; a switched or
detached worktree's branches are preserved, and `remove` reports the reason.
`get --detailed` reports each active repository's current branch (`null` when
detached or unavailable).

`remove --dry-run` performs local inventory, settings preflight, and branch
planning without filesystem, settings, Git, network, or remote mutations. It
succeeds for dirty repositories and user or unverified content and reports `removed: false`, `status:
"preview"` in JSON. Remote branch eligibility is marked for execution-time
revalidation because dry-run does not fetch.

Removal inventories the selected directory from disk rather than using metadata
ownership as deletion authority. Missing, inconsistent, or malformed workspace
metadata does not block removal. It discovers nested repositories, standalone
clones, linked worktrees, and initialized submodules without following links.
All working copies are checked for staged, unstaged, untracked, and ignored
content. Normal removal scans the workspace once. Confirmation and execution
consume that initial inventory and dirty status without repeating the recursive
scan or Git status checks. Files and edits appearing afterward (including while
awaiting confirmation or cleaning settings) may be deleted without another
warning. Boundary, registration/lock, external-settings, and recovery validations
remain; recovery retries may recheck Git status.
Interactive removal presents one summary of the selected directory, dirty
repositories, user or unverified non-repository paths, linked worktrees, settings
edits, and branch decisions before asking whether to discard content and continue
(default No). Generated files are exempt only when valid matching metadata and
fingerprints verify them; missing or invalid metadata is treated conservatively.
Declining
returns exit 8 / `cancelled` without changing repositories,
workspace files, or integrations. JSON/non-interactive removal does not prompt:
it returns exit 2 / `dirty_worktree` for dirty repositories, or exit 2 /
`user_content` for user or unverified content alone, unless `--force` is supplied.
An explicit
`--force` skips the question but retains the warning in the output. It does not
override Git worktree locks or other structural safety checks.

Removal deletes every inventoried file and directory inside the selected
workspace, including edited/unrecorded guidance, copied helpers, local settings,
and all runtime content. Clean standalone repositories and their local Git
history are included. Links and junctions are unlinked, never traversed.
External source repositories and checkouts are protected. Failure to inspect Git
status is an error; unsafe roots and external Git administration dependencies
cannot be overridden with `--force`. Create/update ownership and preservation
rules are unchanged.

The existing journal records the directory inventory and deletion progress.
Reversible failures restore staged contents; incomplete deletion/finalization
retains recovery evidence for another `remove` attempt. Partially removed
repository contents with unavailable Git status require explicit `--force` on
retry. The workspace root is removed only after its selected contents are gone.
The exact legacy work-root sidecars `.NAME.lock` and
`.NAME.vscode-settings.lock` are also removed when they are empty regular files.
Nonempty files, redirected paths, and shared settings locks are not adopted.

Managed Windows Terminal profiles are removed by GUID from all discovered
settings files (or the explicit test override), together with matching default
profile references. When a profile exists, its starting directory must match the
selected workspace; a same-named workspace in another root is not removed.
The entire local `.vscode` directory is removed with the workspace, even if its
settings are malformed. Unrelated external profiles/settings, shared creation
profiles, installed skills, and global agent history are preserved. The selected
external settings files are parsed and snapshotted before confirmation. Malformed external settings
return exit 2 / `invalid_settings` without removing workspace tracking. Changed
settings return exit 6 / `removal_changed`; write failures return
`settings_error`, and incomplete cleanup/rollback returns exit 7 /
`partial_cleanup`. Earlier settings writes are rolled back only if their current
bytes still match this operation's writes; concurrent edits are never knowingly
overwritten. LOCI holds locks for each settings resource while
revalidating and applying cleanup, but external editors do not participate in
those locks.

Removal errors include structured `error.details` where available, identifying
the workspace, affected paths, or rollback failures. Successful removal data
includes `removed` and `status` (`removed` or `not_found`).
Removal data also includes `user_content`, the complete array of user or
unverified paths; human-readable output limits the displayed list.
`removed` means the workspace directory and selected settings are gone.
`not_found` is reserved for absent resources and an absent workspace directory,
never a surviving checkout or ordinary leftover file.
Close active workspace processes before removal to avoid their recreating
runtime files.

If a workspace's directory is already missing (removed outside the CLI, or
left behind by an earlier partial removal) when `remove` runs, there is no
on-disk metadata to consult. In that case `remove` scans every repository
under `--code-root` for a worktree registration rooted at the missing
workspace path and force-removes any it finds, honoring `--delete-branch`.
This prevents orphaned, unreachable worktree entries and stale branches from
accumulating silently in the source repository.

All commands support `--json` except `completions` and `session-launch`
(plain-output utility commands used for shell-completion scripts and internal
agent-session relaunch, not part of the workspace-lifecycle contract). JSON
output follows `cli-output.schema.json` and is the only stdout content in
JSON mode. The v2 envelope and LOCI-owned payload data use
snake_case property names.

Completion generation is Rust-local. Generated shell syntax is output for the
selected shell and is not a runtime dependency on another implementation.
The internal `session-launch` entry point remains callable by generated launchers
but is excluded from public help and shell-completion suggestions.
Only one launcher may use a given persistent-session marker while its child is
running. A simultaneous launch for that marker fails with retry guidance; other
workspace sessions remain independent. First-start shell failures restore the
previous marker state instead of marking a nonexistent session as resumable.

The Rust client provides `new`, `update`, `get`, `remove`, `config`, and
`completions`.

## Process exit codes

| Code | Meaning |
| ---: | --- |
| 0 | Success |
| 2 | Invalid command-line usage or validation |
| 3 | Requested workspace or repository was not found |
| 4 | Required platform capability is unavailable |
| 5 | Git operation failed |
| 6 | Workspace mutation failed and was rolled back |
| 7 | Cleanup was only partially completed |
| 8 | User cancelled or declined confirmation |
| 1 | Unexpected internal failure |

Human-readable warnings and errors go to stderr. In JSON mode, diagnostics appear
only in the stdout envelope; failures still return the corresponding nonzero code.
This includes command-line parsing failures when `--json` is supplied as an
option. Help and version requests remain successful, plain-text early exits.

Removal deletes all selected workspace contents, including unrecorded user files.
External files and link targets remain protected. Failed recovery
must report retained staging paths; a partially completed irreversible cleanup
must not claim that every mutation was rolled back.
