# LOCI repository guidance

## Scope

This repository contains the canonical Rust implementation of LOCI.
Implement product changes in the crate root; keep the shared contracts and
documentation consistent with the Rust CLI.

## Architecture

- `src/` contains the standalone CLI and lifecycle services.
- `tests/` contains unit and integration coverage.
- `contracts/` contains persisted metadata, profile, session, Neovim, and JSON
  output schemas consumed by Rust.
- `install.ps1` and `install.sh` install published releases; they must keep
  matching behavior and options. `install-from-source.ps1` installs the
  current source tree with Cargo.
- The Rust binary must not invoke or require Python, Go, or PowerShell.

## Validation

From the repository root, run:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features
cargo test --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

For installer changes, run `shellcheck -s sh install.sh` and install into a
temporary `-BinDir`/`--bin-dir` (and `-ConfigDir`/`--config-dir`) with both
scripts; Windows PowerShell 5.1 must keep working.

Use temporary workspace roots and Windows Terminal settings fixtures in tests.
Never modify a user's real terminal settings from test code.

## Safety and workflow

- Preserve unmanaged workspace content and keep lifecycle mutations
  transactional.
- For workspace metadata, migrate supported legacy formats and accept compatible
  newer versions while preserving unknown fields and version requirements.
  Reject unsupported minimum-reader requirements before metadata-driven mutation.
  Other contracts still reject unsupported schema versions.
- Do not commit secrets, credentials, personal configuration, or generated
  build output.
- Do not commit, push, or change repository visibility without explicit
  confirmation.
