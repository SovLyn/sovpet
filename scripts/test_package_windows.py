# SPDX-License-Identifier: LicenseRef-MITNC-1.1
# Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

import hashlib
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import package_windows as release


class PortablePackageTests(unittest.TestCase):
    def test_only_the_manifest_tag_is_accepted(self):
        tag = release.version_tag("")
        self.assertEqual(release.version_tag(tag), tag)
        for wrong in (tag[1:], tag + "0", tag + "-preview", tag + "/other"):
            with self.subTest(tag=wrong), self.assertRaises(SystemExit):
                release.version_tag(wrong)

    def test_zip_contains_only_public_files_and_has_a_portable_checksum(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            exe = root / "sovpet.exe"
            exe.write_bytes(b"test executable")
            for name in ("default-skin/skin.toml", "sovpet.pdb", ".env", "memory.sqlite3"):
                path = root / name
                path.parent.mkdir(exist_ok=True)
                path.write_text("excluded", encoding="utf-8")
            tag = release.version_tag("")
            output = root / "output.txt"
            with patch.object(release, "DIST", root), patch.dict(os.environ, GITHUB_OUTPUT=str(output)):
                release.package(tag, exe, b"test notices")
            archive = root / f"Sovpet-{tag}-windows-x64.zip"
            self.assertEqual(output.read_text().strip(), f"archive={archive.name}")
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            self.assertEqual(archive.with_suffix(".zip.sha256").read_bytes(),
                             f"{digest}  {archive.name}\n".encode("ascii"))
            with ZipFile(archive) as z:
                self.assertCountEqual(z.namelist(), [
                    "sovpet.exe", "LICENSE", "README.txt", "THIRD-PARTY-NOTICES.txt",
                    "assets/snowcap/skin.toml", "assets/snowcap/idle.png",
                ])
                self.assertEqual(z.read("LICENSE"), (release.ROOT / "LICENSE").read_bytes())
                self.assertEqual(z.read("sovpet.exe"), exe.read_bytes())
                self.assertEqual(z.read("THIRD-PARTY-NOTICES.txt"), b"test notices")


if __name__ == "__main__":
    unittest.main()
