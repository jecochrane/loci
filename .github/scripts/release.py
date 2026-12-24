"""Prepare verified CI artifacts for a draft GitHub Release."""

import argparse
import hashlib
import pathlib
import re
import shutil
import sys
import tomllib

TARGETS = {
    "windows-amd64": "zip",
    "linux-amd64": "tar.gz",
    "darwin-amd64": "tar.gz",
    "darwin-arm64": "tar.gz",
}


def check_version(tag: str, root: pathlib.Path) -> str:
    with (root / "Cargo.toml").open("rb") as cargo_file:
        cargo_version = tomllib.load(cargo_file)["package"]["version"]
    if tag != f"v{cargo_version}":
        raise ValueError(f"Version mismatch: tag={tag!r}, Cargo.toml={cargo_version!r}")
    return cargo_version


def assemble(version: str, artifacts: pathlib.Path, output: pathlib.Path) -> None:
    expected_directories = {f"loci-rust-{target}" for target in TARGETS}
    if {entry.name for entry in artifacts.iterdir()} != expected_directories:
        raise ValueError("Artifact set does not match the four release targets")

    verified = []
    for target, extension in TARGETS.items():
        directory = artifacts / f"loci-rust-{target}"
        archive_name = f"loci_{version}_{target.replace('-', '_')}.{extension}"
        if {entry.name for entry in directory.iterdir()} != {archive_name, "SHA256SUMS"}:
            raise ValueError(f"Unexpected files for {target}")
        archive = directory / archive_name
        checksum = (directory / "SHA256SUMS").read_text(encoding="utf-8").strip()
        match = re.fullmatch(r"([0-9a-fA-F]{64})  (.+)", checksum)
        if not match or match.group(2) != archive_name:
            raise ValueError(f"Invalid checksum entry for {target}")
        with archive.open("rb") as archive_file:
            digest = hashlib.file_digest(archive_file, "sha256").hexdigest()
        if digest != match.group(1).lower():
            raise ValueError(f"Checksum mismatch for {archive_name}")
        verified.append((archive, digest))

    output.mkdir()
    for archive, _ in verified:
        shutil.copyfile(archive, output / archive.name)
    checksums = "".join(
        f"{digest}  {archive.name}\n" for archive, digest in sorted(verified)
    )
    (output / "SHA256SUMS").write_text(checksums, encoding="utf-8", newline="\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    version_parser = commands.add_parser("check-version")
    version_parser.add_argument("tag")
    assemble_parser = commands.add_parser("assemble")
    assemble_parser.add_argument("version")
    assemble_parser.add_argument("artifacts", type=pathlib.Path)
    assemble_parser.add_argument("output", type=pathlib.Path)
    args = parser.parse_args()
    try:
        if args.command == "check-version":
            check_version(args.tag, pathlib.Path.cwd())
        else:
            assemble(args.version, args.artifacts, args.output)
    except (OSError, ValueError, KeyError) as error:
        sys.exit(f"Release preparation failed: {error}")


if __name__ == "__main__":
    main()
