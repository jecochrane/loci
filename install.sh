#!/bin/sh
# Installs LOCI from a GitHub Release, optionally with the LOCI Neovim configuration.
#
#   curl -LsSf https://raw.githubusercontent.com/jecochrane/loci/main/install.sh | sh
#   curl -LsSf https://raw.githubusercontent.com/jecochrane/loci/main/install.sh | sh -s -- --with-nvim
set -eu

REPO="jecochrane/loci"
NVIM_CONFIG_REPO="https://github.com/jecochrane/nvim-config.git"
MIN_NVIM="0.11.2"

usage() {
    cat <<EOF
Usage: install.sh [options]

  --version X.Y.Z    Install this release (default: latest)
  --bin-dir DIR      Install loci here (default: ~/.local/bin)
  --with-nvim        Also install the LOCI Neovim configuration
  --config-dir DIR   Neovim configuration directory (default: Neovim's)
  --replace-config   Back up and replace an existing Neovim configuration
  --no-modify-path   Do not add the install directory to your shell profile
  -h, --help         Show this help
EOF
}

die() {
    echo "error: $*" >&2
    exit 1
}

version=""
bin_dir="$HOME/.local/bin"
with_nvim=0
config_dir=""
replace_config=0
modify_path=1
while [ $# -gt 0 ]; do
    case "$1" in
        --version) [ $# -ge 2 ] || die "--version needs a value"; version="${2#v}"; shift 2 ;;
        --bin-dir) [ $# -ge 2 ] || die "--bin-dir needs a value"; bin_dir="$2"; shift 2 ;;
        --with-nvim) with_nvim=1; shift ;;
        --config-dir) [ $# -ge 2 ] || die "--config-dir needs a value"; config_dir="$2"; shift 2 ;;
        --replace-config) replace_config=1; shift ;;
        --no-modify-path) modify_path=0; shift ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; die "unknown option: $1" ;;
    esac
done

os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
    Linux)
        case "$arch" in
            x86_64 | amd64) target="linux_amd64" ;;
            *) die "no LOCI release is available for Linux $arch; build from source instead" ;;
        esac
        ;;
    Darwin)
        # Report Apple silicon correctly even when this shell runs under Rosetta.
        if [ "$arch" = "arm64" ] || [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = "1" ]; then
            target="darwin_arm64"
        else
            target="darwin_amd64"
        fi
        ;;
    *) die "no LOCI release is available for $os; on Windows, use install.ps1" ;;
esac

if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL --retry 3 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q -O "$2" "$1"; }
else
    die "curl or wget is required"
fi

if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
    die "sha256sum or shasum is required"
fi

# Succeeds when version $1 is at least version $2 (both X.Y.Z).
version_at_least() {
    old_ifs="$IFS"
    IFS=.
    # shellcheck disable=SC2086
    set -- $1 $2
    IFS="$old_ifs"
    [ "$1" -gt "$4" ] && return 0
    [ "$1" -lt "$4" ] && return 1
    [ "$2" -gt "$5" ] && return 0
    [ "$2" -lt "$5" ] && return 1
    [ "$3" -ge "$6" ]
}

# Check Neovim prerequisites before changing anything.
if [ "$with_nvim" -eq 1 ]; then
    missing=""
    command -v git >/dev/null 2>&1 || missing="$missing
  Git (https://git-scm.com/downloads)"
    nvim_version=""
    if command -v nvim >/dev/null 2>&1; then
        nvim_version="$(nvim --version | head -n 1 | sed -n 's/^NVIM v\([0-9]*\.[0-9]*\.[0-9]*\).*/\1/p')"
    fi
    if [ -z "$nvim_version" ] || ! version_at_least "$nvim_version" "$MIN_NVIM"; then
        missing="$missing
  Neovim $MIN_NVIM or newer (https://github.com/neovim/neovim/releases)"
    fi
    [ -z "$missing" ] || die "install these first, then rerun:$missing"

    if [ -z "$config_dir" ]; then
        config_dir="${XDG_CONFIG_HOME:-$HOME/.config}/${NVIM_APPNAME:-nvim}"
    fi
    # Staging and backup paths are siblings, so drop trailing slashes.
    while [ "${config_dir%/}" != "$config_dir" ] && [ "${config_dir%/}" != "" ]; do
        config_dir="${config_dir%/}"
    done
    has_config=0
    if [ -d "$config_dir" ] && [ -n "$(ls -A "$config_dir")" ]; then
        has_config=1
    elif [ -e "$config_dir" ] && [ ! -d "$config_dir" ]; then
        die "$config_dir exists and is not a directory"
    fi
    if [ "$has_config" -eq 1 ] && [ "$replace_config" -ne 1 ]; then
        die "$config_dir already contains a Neovim configuration; pass --replace-config to back it up and replace it"
    fi
fi

if [ -n "$version" ]; then
    base="https://github.com/$REPO/releases/download/v$version"
else
    base="https://github.com/$REPO/releases/latest/download"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' INT TERM

fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" ||
    die "could not download $base/SHA256SUMS; check the version and your connection"
line="$(grep -E "^[0-9a-f]{64} +\*?loci_[^ ]+_${target}\.tar\.gz$" "$tmp/SHA256SUMS" | head -n 1 || true)"
[ -n "$line" ] || die "the release has no $target archive"
expected="${line%% *}"
asset="${line##* }"
asset="${asset#\*}"

echo "Downloading $asset"
fetch "$base/$asset" "$tmp/$asset" || die "could not download $base/$asset"
actual="$(sha256 "$tmp/$asset")"
[ "$actual" = "$expected" ] || die "checksum mismatch for $asset (expected $expected, got $actual)"

mkdir "$tmp/extracted"
tar -xzf "$tmp/$asset" -C "$tmp/extracted" || die "could not extract $asset"
[ -f "$tmp/extracted/loci" ] || die "$asset does not contain loci"

mkdir -p "$bin_dir"
bin_dir="$(cd "$bin_dir" && pwd)"
dest="$bin_dir/loci"
if [ -f "$dest" ] && [ "$(sha256 "$dest")" = "$(sha256 "$tmp/extracted/loci")" ]; then
    echo "$("$dest" --version) is already up to date at $dest"
else
    # Copy next to the destination, then rename, so a running loci keeps working.
    cp "$tmp/extracted/loci" "$bin_dir/.loci.tmp.$$"
    chmod +x "$bin_dir/.loci.tmp.$$"
    mv -f "$bin_dir/.loci.tmp.$$" "$dest"
    echo "Installed $("$dest" --version) to $dest"
fi

case ":$PATH:" in
    *":$bin_dir:"* | *":$bin_dir/:"*) ;;
    *)
        if [ "$modify_path" -eq 0 ]; then
            echo "warning: $bin_dir is not on PATH; add it to run loci by name." >&2
        else
            case "$(basename "${SHELL:-sh}")" in
                zsh) profile="${ZDOTDIR:-$HOME}/.zshrc" ;;
                bash)
                    if [ "$os" = "Darwin" ]; then profile="$HOME/.bash_profile"; else profile="$HOME/.bashrc"; fi
                    ;;
                fish) profile="${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish" ;;
                *) profile="$HOME/.profile" ;;
            esac
            case "$profile" in
                *.fish) path_line="fish_add_path \"$bin_dir\"" ;;
                *) path_line="export PATH=\"$bin_dir:\$PATH\"" ;;
            esac
            if [ -f "$profile" ] && grep -qxF "$path_line" "$profile"; then
                echo "$profile already adds $bin_dir to PATH. Open a new terminal to use loci."
            else
                mkdir -p "$(dirname "$profile")"
                printf '\n# Added by the LOCI installer\n%s\n' "$path_line" >>"$profile"
                echo "Added $bin_dir to PATH in $profile. Open a new terminal to use loci."
            fi
        fi
        ;;
esac

if [ "$with_nvim" -eq 1 ]; then
    stamp="$(date +%Y%m%d%H%M%S)"
    stage="$config_dir.loci-staging-$stamp"
    mkdir -p "$(dirname "$config_dir")"
    GIT_TERMINAL_PROMPT=0 git clone --quiet "$NVIM_CONFIG_REPO" "$stage" ||
        die "could not clone $NVIM_CONFIG_REPO"
    backup=""
    if [ "$has_config" -eq 1 ]; then
        backup="$config_dir.backup-$stamp"
        mv "$config_dir" "$backup"
    elif [ -d "$config_dir" ]; then
        rmdir "$config_dir"
    fi
    if ! mv "$stage" "$config_dir"; then
        [ -z "$backup" ] || [ -e "$config_dir" ] || mv "$backup" "$config_dir"
        rm -rf "$stage"
        die "could not install the Neovim configuration to $config_dir"
    fi
    [ -z "$backup" ] || echo "Backed up the previous configuration to $backup"
    echo "Installed the Neovim configuration to $config_dir. Plugins install on the first start of nvim."
fi
