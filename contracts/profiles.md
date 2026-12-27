# Creation profile contract

`profiles.schema.json` defines reusable defaults for workspace creation. Profiles
apply only to `new`; update, get, and remove commands
never discover or reapply them. A profile is not workspace metadata, and clients
must not persist its name or source document.

The document uses `schema_version: 2`. Profile names are non-empty,
case-sensitive object keys. `default_profile` is optional, but when present it
must exactly name an entry in `profiles`. Unknown or mistyped properties are
invalid. Clients must reject unsupported schema versions rather than attempting
to interpret them. Version 2 intentionally does not accept the prior
camelCase v1 format or migrate it automatically.

Profiles may contain active and helper repositories plus creation settings for
branches, helper materialization, agents and persistent sessions, shell and
launch behavior (including the Copilot model), Neovim, terminal and guidance
generation, fetch/open behavior, description, work item, icon, and tab color.
Values are optional so omission is
different from an explicit Boolean, empty repository array, or string value.

Workspace names, `code_root`, and `work_root` are deliberately excluded. A
repository name is resolved relative to the command's effective `code_root`;
absolute repository paths continue to follow the normal client rules.

## Configuration discovery and selection

Clients resolve one configuration path, without searching the current
repository or workspace:

1. `--config PATH`;
2. `LOCI_CONFIG`, when set to a non-empty value;
3. the platform user configuration directory plus
   `LOCI/profiles.json`.

The platform defaults follow the host user configuration directory:

- Windows: `%AppData%\LOCI\profiles.json`;
- macOS: `$HOME/Library/Application Support/LOCI/profiles.json`;
- other Unix: `$XDG_CONFIG_HOME/LOCI/profiles.json`, or
  `$HOME/.config/LOCI/profiles.json` when `XDG_CONFIG_HOME` is empty.

If the platform-default file does not exist, creation behaves as it did before
profiles. A missing explicit `--config` target or
`LOCI_CONFIG` target is an error.

`--profile NAME` selects that exact, case-sensitive key.
Without an explicit name, clients use `default_profile` when present; a valid
file without `default_profile` supplies no profile. A configured default or
explicit selection that is absent from `profiles` is an error.

`--no-profile` skips path discovery, file reads, parsing, and
validation. It is the recovery path for a broken user configuration and cannot
be combined with an explicit profile or configuration path.

## Merge and precedence

Profile repository arrays are additive with repositories supplied by the
creation command. Profile entries come first, command entries are appended, and
duplicates are removed with stable, case-insensitive comparison. After merging,
normal validation still rejects a repository assigned incompatible active and
helper roles.

All other values are scalar overrides:

1. an explicitly supplied CLI option;
2. the selected profile value;
3. the client's existing built-in default.

Explicit `false` must therefore remain distinguishable from an omitted Boolean.
The CLI exposes complementary positive and negative switches for profile Boolean
fields so an explicit `false` remains distinguishable from an omitted Boolean.

Profile resolution and validation must finish before any workspace,
worktree, guidance, or integration side effect begins.

## Errors and security

Malformed JSON, schema violations, unsupported versions, missing selected or
default profiles, missing explicit/environment paths, and normal post-merge
validation failures are usage/configuration errors (process exit code 2).
Clients must not silently fall back to another profile or built-in defaults.
Human-readable diagnostics go to stderr; JSON mode uses its normal failure
envelope.

Profile files can contain launch commands and absolute paths. Treat them as
user-authored executable configuration: review them before use or sharing and
do not implicitly load profile files from repositories or workspaces.

## Copilot persistent-session example

This document selects Copilot and enables persistent sessions while leaving
workspace roots to the command:

```json
{
  "schema_version": 2,
  "default_profile": "copilot",
  "profiles": {
    "copilot": {
      "active_repos": ["app"],
      "helper_repos": ["docs"],
      "agent": "copilot",
      "persist_agent_session": true
    }
  }
}
```

Select it with the Rust CLI:

```bash
loci new feature --config "$HOME/.config/LOCI/profiles.json" \
  --profile copilot --open
```

The resulting launch state stores a session identity in workspace metadata and
reopens Copilot with that identity. If discovery finds a malformed file, use
`loci new ... --no-profile` with
explicit repositories as the recovery path.

## Built-in presets

`new --preset orchestrator` selects defaults embedded in the binary rather than a
user profile. It skips all configuration discovery, reads, and validation,
including `LOCI_CONFIG`. It conflicts with `--profile` and `--config`;
`--no-profile` is accepted but redundant. It does not modify `config init` or
install a profile into the user's configuration.

The orchestrator preset defaults to no repositories, Copilot, persistent sessions,
and orchestrator guidance. The guidance keeps the always-loaded coordination
rules (discover before creating, relay changes instead of editing, no commits
without approval) and points to the bundled `loci` skill for relay and fan-out
steps; creation does not install the skill. It does not automatically open a terminal, enable
Neovim, or bypass agent permissions. Other terminal-integration defaults are
unchanged. `--agent claude` and `--agent codex` select the other supported agents.
Explicit CLI options override preset defaults using the same merge rules as
profiles, including complementary Boolean switches.

The preset permits empty initial creation without requiring `--no-active-repos`.
An explicit `--active-repo` can add repositories; an explicit `--no-active-repos`
still conflicts with `--active-repo`. Applying the preset never removes existing
repositories. Effective workspace `purpose: "orchestrator"` is persisted so
guidance survives updates; the preset's name or configuration source is not.

Profile validation and precedence are covered by the profile module tests and
`tests/cli_json.rs`.
