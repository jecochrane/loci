# Shared contracts

These language-neutral files define the persisted and automation interfaces
used by the canonical Rust LOCI client.

- `agents.json` is the built-in agent registry.
- `workspace.schema.json` describes `.loci/workspace.json`.
- `session.schema.json` describes persistent-session markers.
- `profiles.schema.json` and `profiles.md` define creation-profile behavior.
- `cli-output.schema.json` describes machine-readable CLI output.
- `cli.md` maps commands and options and defines process exit codes.
- `profiles.md` also defines the config-independent built-in orchestrator preset.

Contract schema versions are independent from the product version. JSON
property names are snake_case and enum values are lowercase snake_case.
Readers preserve unknown properties when rewriting supported documents where
the schema permits them. Except for workspace metadata as described below,
readers reject unsupported schema versions rather than guessing their meaning.

The current workspace metadata schema is version 9. Profiles, session markers,
the built-in agent registry, and CLI JSON envelopes are version 2. These
non-workspace formats remain incompatible with their previous PascalCase/camelCase
formats and are not migrated automatically.

### Workspace metadata compatibility

Workspace schema numbers identify format revisions, not app releases or an
exact-version access gate. Additive fields with safe defaults do not require a
schema bump. `workspace.schema.json` describes the canonical snake_case family
(v9 and compatible later revisions), not all historical inputs.

Readers normalize the known pre-v9 PascalCase properties and `Junction`/`Copy`
helper modes to their canonical names. Known compatible snake_case documents
with earlier positive versions are also normalized to v9. Recognizable
unversioned legacy documents require `Name`, `Path`, and `Branch`. Optional
legacy repository lists default to empty; conflicting aliases, malformed
versions, missing identity fields, and incompatible known field values are
errors, not invitations to reset metadata. Arbitrary unknown keys, including
nested keys, are never renamed.

Normalization is in memory only. Inspection does not rewrite workspace metadata.
A successful metadata-changing lifecycle operation persists normalized metadata
using the existing transaction and atomic replacement. A failed operation
retains the original bytes. Existing session identities and unknown properties,
including repository-record extensions, survive compatible updates.

An optional positive integer `min_reader_version` declares the minimum reader
contract revision needed for safe interpretation. This reader supports revision
9; omission means the baseline v9 reader. Compatible newer `schema_version`
values are accepted and retained, together with their minimum-reader marker.
An unsupported minimum-reader requirement blocks metadata-driven operations
with an upgrade diagnostic before mutation. Future breaking writers must raise
that requirement and provide migrations; retaining unknown fields alone cannot
prove that changed semantics are compatible. Previously released binaries must
be upgraded to gain these compatibility rules.

Legacy repository ownership can be restored for explicitly listed active
repositories with verifiable linked-worktree registrations and helper
junctions/symlinks with verifiable targets. This includes early v9 metadata with
empty ownership records and no generated-file fingerprints, not just pre-v9
documents. Recovery is in memory until a successful update; partial ownership
records are not filled in automatically. The source of a copied helper cannot
be proven from old list-only metadata; it remains readable, but metadata-driven
mutation fails without changing it. Other missing ownership records
never authorize adoption. Generated-file ownership
is not invented: unowned or edited guidance is preserved with existing warnings.

Workspace metadata records repository source/destination identities and generated
file fingerprints. Create/update do not adopt content with unprovable ownership.
Discovery still requires valid metadata; ordinary folders are skipped and
invalid entries are warned and omitted from unfiltered listings, not interpreted
through legacy discovery. Named lookup continues to report invalid metadata as
an error.

Removal instead uses the selected directory as its deletion boundary. All
contents, including unrecorded files and repositories, are included regardless
of missing or malformed workspace metadata. One disk inventory drives dirty
repository confirmation and execution. External source repositories and link
targets remain protected; local clones and their Git history are deleted.
External settings are preflighted, and recovery evidence remains until cleanup
succeeds. Settings rollback preserves concurrent edits; no inventory database
is introduced. Dry-run exposes the same plan without mutation.
Workspace metadata may record each active repository's base ref; removal uses
it to delete only local branches proven merged into that base, by ancestry or
a conflict-free trial merge that leaves the base tree unchanged (including squash
merges). Remote branch deletion is explicit and applies the same merge proof
after fetching.

Optional workspace `purpose: "orchestrator"` preserves effective coordination
guidance across lifecycle operations without persisting a profile source.
Agent-specific bundled skills live in `skills/loci-create/` and are
selected during explicit installation for Copilot, Claude Code, or Codex.

Configuration, metadata, integration settings, and session markers use staged
atomic replacement. Workspace mutations, session launches, managed integration
updates, and skill installations also use operating-system file locks keyed by
resource identity. Lock files live in the user cache, not beside managed files,
and are intentionally persistent because the OS releases held locks on process
exit. Locks serialize LOCI processes only; they do not coordinate
external editors or other programs modifying the same settings files.

Paths remain host-native strings. `helper_mode` uses the values `junction`
and `copy`; a junction is a Windows directory junction and a POSIX directory
symlink.

JSON mode writes exactly one versioned envelope to stdout. Warnings and failure
details are embedded in that envelope, and failures still return a nonzero
process exit code.

LOCI-launched Neovim instances register local named-pipe or
Unix-socket endpoints under `.loci/nvim-instances/` for external
tooling to query; the CLI itself does not read or validate these
registrations.

These contracts describe stable persisted and automation formats. They do not
imply that other language implementations are supported or required.
