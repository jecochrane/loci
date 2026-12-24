import hashlib
import pathlib
import tempfile
import unittest

import release


class ReleasePreparationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name)

    def artifacts(self):
        root = self.root / "artifacts"
        root.mkdir()
        for target, extension in release.TARGETS.items():
            directory = root / f"loci-rust-{target}"
            directory.mkdir()
            name = f"loci_1.2.3_{target.replace('-', '_')}.{extension}"
            data = target.encode()
            (directory / name).write_bytes(data)
            digest = hashlib.sha256(data).hexdigest()
            (directory / "SHA256SUMS").write_text(f"{digest}  {name}\n")
        return root

    def test_tag_must_match_cargo_package_version(self):
        manifest = self.root / "Cargo.toml"
        for version in ("1.2.3", "1.2.3-rc.1"):
            with self.subTest(version=version):
                manifest.write_text(f'[package]\nversion = "{version}"\n')
                self.assertEqual(release.check_version(f"v{version}", self.root), version)
                for tag in (version, "v1.2.4"):
                    with self.assertRaisesRegex(ValueError, "Version mismatch"):
                        release.check_version(tag, self.root)

    def test_combines_verified_archives_and_checksums(self):
        root = self.artifacts()
        output = self.root / "output"
        release.assemble("1.2.3", root, output)
        checksums = (output / "SHA256SUMS").read_text().splitlines()
        self.assertEqual(len(checksums), 4)
        for line in checksums:
            digest, name = line.split("  ")
            self.assertEqual(hashlib.sha256((output / name).read_bytes()).hexdigest(), digest)

    def test_rejects_missing_or_unexpected_artifacts(self):
        root = self.artifacts()
        directory = root / "loci-rust-linux-amd64"
        (directory / "SHA256SUMS").unlink()
        with self.assertRaisesRegex(ValueError, "Unexpected files"):
            release.assemble("1.2.3", root, self.root / "output")
        self.assertFalse((self.root / "output").exists())

    def test_rejects_missing_or_extra_target(self):
        root = self.artifacts()
        (root / "unexpected").mkdir()
        with self.assertRaisesRegex(ValueError, "Artifact set"):
            release.assemble("1.2.3", root, self.root / "output")

    def test_rejects_wrong_checksum_or_filename(self):
        root = self.artifacts()
        directory = root / "loci-rust-linux-amd64"
        checksums = directory / "SHA256SUMS"
        original = checksums.read_text()
        checksums.write_text(original.replace("linux_amd64", "darwin_amd64"))
        with self.assertRaisesRegex(ValueError, "Invalid checksum entry"):
            release.assemble("1.2.3", root, self.root / "output")
        checksums.write_text("0" * 64 + original[64:])
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            release.assemble("1.2.3", root, self.root / "output")


if __name__ == "__main__":
    unittest.main()
