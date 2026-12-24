#!/usr/bin/env python3
"""Tests for tools/altstore-source.py on IPAs built here from fixture plists.

    python3 -I -B tools/testdata/test_altstore_source.py

Nothing reaches the network; every IPA is written to a temporary folder.
"""
import importlib.util
import io
import json
import plistlib
import sys
import tempfile
import unittest
import zipfile
from contextlib import redirect_stderr
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "altstore-source.py"
# Bytecode beside the script would record its absolute path, and a stray
# tools/__pycache__ is easy to commit.
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("altstore_source", SCRIPT)
altstore_source = importlib.util.module_from_spec(spec)
spec.loader.exec_module(altstore_source)

REPOSITORY = "example/tsuburu"
TAG = "v1.2.3"
DATE = "2026-12-24T00:00:00Z"

BASE_INFO = {
    "CFBundleIdentifier": "la.tsuburu.tsuburu",
    "CFBundleName": "tsuburu",
    "CFBundleExecutable": "tsuburu",
    "CFBundleShortVersionString": "1.2.3",
    "CFBundleVersion": "1.2.3",
    "MinimumOSVersion": "14.0",
}


def write_ipa(folder, info, extra=None, binary_plist=True):
    """Writes Payload/tsuburu.app with `info` as its Info.plist, plus `extra`
    entries (archive path -> bytes), and returns the IPA's path."""
    path = Path(folder) / "tsuburu-1.2.3-unsigned.ipa"
    fmt = plistlib.FMT_BINARY if binary_plist else plistlib.FMT_XML
    with zipfile.ZipFile(path, "w") as ipa:
        ipa.writestr("Payload/tsuburu.app/Info.plist", plistlib.dumps(info, fmt=fmt))
        ipa.writestr("Payload/tsuburu.app/tsuburu", b"\0" * 64)
        for name, content in (extra or {}).items():
            ipa.writestr(name, content)
    return path


def build(ipa, tag=TAG):
    return altstore_source.build_source(ipa, tag=tag, repository=REPOSITORY, date=DATE)


class BuildSource(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)

    def test_describes_the_ipa_of_the_same_tag(self):
        ipa = write_ipa(self.folder.name, BASE_INFO)
        source = build(ipa)
        app = source["apps"][0]
        version = app["versions"][0]

        self.assertEqual(source["name"], "tsuburu")
        self.assertEqual(len(source["apps"]), 1)
        self.assertEqual(app["bundleIdentifier"], "la.tsuburu.tsuburu")
        self.assertEqual(len(app["versions"]), 1)
        self.assertEqual(version["version"], "1.2.3")
        self.assertEqual(version["buildVersion"], "1.2.3")
        self.assertEqual(version["date"], DATE)
        self.assertEqual(version["minOSVersion"], "14.0")
        self.assertEqual(version["size"], ipa.stat().st_size)
        self.assertEqual(
            version["downloadURL"],
            "https://github.com/example/tsuburu/releases/download/v1.2.3/tsuburu-1.2.3-unsigned.ipa",
        )
        self.assertRegex(version["sha256"], r"^[0-9a-f]{64}$")
        self.assertTrue(
            app["iconURL"].startswith(
                "https://raw.githubusercontent.com/example/tsuburu/v1.2.3/"
            )
        )

    def test_unsigned_app_declares_no_entitlements_and_no_privacy_keys(self):
        source = build(write_ipa(self.folder.name, BASE_INFO))
        self.assertEqual(
            source["apps"][0]["appPermissions"], {"entitlements": [], "privacy": {}}
        )

    def test_privacy_keys_come_from_the_info_plist(self):
        info = dict(
            BASE_INFO,
            NSCameraUsageDescription="Scan a code.",
            NSPhotoLibraryAddUsageDescription="Save a page.",
        )
        source = build(write_ipa(self.folder.name, info, binary_plist=False))
        self.assertEqual(
            source["apps"][0]["appPermissions"]["privacy"],
            {
                "NSCameraUsageDescription": "Scan a code.",
                "NSPhotoLibraryAddUsageDescription": "Save a page.",
            },
        )

    def test_privacy_keys_of_app_extensions_are_included(self):
        extension = plistlib.dumps({"NSMicrophoneUsageDescription": "Listen."})
        ipa = write_ipa(
            self.folder.name,
            BASE_INFO,
            {"Payload/tsuburu.app/PlugIns/share.appex/Info.plist": extension},
        )
        self.assertEqual(
            build(ipa)["apps"][0]["appPermissions"]["privacy"],
            {"NSMicrophoneUsageDescription": "Listen."},
        )

    def test_does_not_opt_in_to_discovery(self):
        source = build(write_ipa(self.folder.name, BASE_INFO))
        self.assertNotIn("nsfw", source)

    def test_output_is_json(self):
        source = build(write_ipa(self.folder.name, BASE_INFO))
        self.assertEqual(json.loads(json.dumps(source)), source)

    def test_refuses_a_tag_that_is_not_the_app_version(self):
        ipa = write_ipa(self.folder.name, BASE_INFO)
        with self.assertRaisesRegex(altstore_source.SourceError, "1.2.3"):
            build(ipa, tag="v1.2.4")

    def test_refuses_a_signed_app(self):
        ipa = write_ipa(
            self.folder.name,
            BASE_INFO,
            {"Payload/tsuburu.app/_CodeSignature/CodeResources": b"x"},
        )
        with self.assertRaisesRegex(altstore_source.SourceError, "signed"):
            build(ipa)

    def test_refuses_an_embedded_provisioning_profile(self):
        ipa = write_ipa(
            self.folder.name,
            BASE_INFO,
            {"Payload/tsuburu.app/embedded.mobileprovision": b"x"},
        )
        with self.assertRaisesRegex(altstore_source.SourceError, "signed"):
            build(ipa)

    def test_refuses_an_ipa_without_exactly_one_app(self):
        path = Path(self.folder.name) / "empty.ipa"
        with zipfile.ZipFile(path, "w") as ipa:
            ipa.writestr("Payload/readme.txt", b"")
        with self.assertRaisesRegex(altstore_source.SourceError, "one app"):
            build(path)

    def test_refuses_missing_version_keys(self):
        info = {k: v for k, v in BASE_INFO.items() if k != "CFBundleVersion"}
        with self.assertRaisesRegex(altstore_source.SourceError, "CFBundleVersion"):
            build(write_ipa(self.folder.name, info))

    def test_refuses_a_repository_that_is_not_owner_and_name(self):
        ipa = write_ipa(self.folder.name, BASE_INFO)
        for repository in ["tsuburu", "a/b/c", "a/b c", "https://github.com/a/b"]:
            with self.subTest(repository=repository):
                with self.assertRaises(altstore_source.SourceError):
                    altstore_source.build_source(
                        ipa, tag=TAG, repository=repository, date=DATE
                    )

    def test_refuses_a_signed_app_extension(self):
        for entry in ["_CodeSignature/CodeResources", "embedded.mobileprovision"]:
            with self.subTest(entry=entry):
                ipa = write_ipa(
                    self.folder.name,
                    BASE_INFO,
                    {f"Payload/tsuburu.app/PlugIns/share.appex/{entry}": b"x"},
                )
                with self.assertRaisesRegex(altstore_source.SourceError, "signed"):
                    build(ipa)

    def test_refuses_a_signed_framework(self):
        ipa = write_ipa(
            self.folder.name,
            BASE_INFO,
            {
                "Payload/tsuburu.app/Frameworks/x.framework/_CodeSignature/CodeResources": b"x"
            },
        )
        with self.assertRaisesRegex(altstore_source.SourceError, "signed"):
            build(ipa)

    def test_refuses_a_malformed_info_plist(self):
        path = Path(self.folder.name) / "tsuburu-1.2.3-unsigned.ipa"
        with zipfile.ZipFile(path, "w") as ipa:
            ipa.writestr(
                "Payload/tsuburu.app/Info.plist", b"<?xml version='1.0'?><plist><dict>"
            )
        with self.assertRaisesRegex(altstore_source.SourceError, "property list"):
            build(path)

    def test_refuses_an_app_without_an_info_plist(self):
        path = Path(self.folder.name) / "tsuburu-1.2.3-unsigned.ipa"
        with zipfile.ZipFile(path, "w") as ipa:
            ipa.writestr("Payload/tsuburu.app/tsuburu", b"\0")
        with self.assertRaisesRegex(altstore_source.SourceError, "Info.plist"):
            build(path)

    def test_refuses_an_info_plist_that_is_not_a_dictionary(self):
        path = Path(self.folder.name) / "tsuburu-1.2.3-unsigned.ipa"
        with zipfile.ZipFile(path, "w") as ipa:
            ipa.writestr("Payload/tsuburu.app/Info.plist", plistlib.dumps(["a"]))
        with self.assertRaisesRegex(altstore_source.SourceError, "dictionary"):
            build(path)

    def test_refuses_a_date_in_another_shape(self):
        ipa = write_ipa(self.folder.name, BASE_INFO)
        for date in ["2026-12-24", "2026-12-24T00:00:00+09:00", "yesterday"]:
            with self.subTest(date=date):
                with self.assertRaisesRegex(altstore_source.SourceError, "date"):
                    altstore_source.build_source(
                        ipa, tag=TAG, repository=REPOSITORY, date=date
                    )

    def test_refuses_a_tag_in_another_shape(self):
        ipa = write_ipa(self.folder.name, BASE_INFO)
        for tag in ["1.2.3", "v1.2.3#x", "v1.2%33", "v1.2.3/x"]:
            with self.subTest(tag=tag):
                with self.assertRaisesRegex(altstore_source.SourceError, "tag"):
                    build(ipa, tag=tag)

    def test_refuses_an_ipa_file_name_in_another_shape(self):
        ipa = write_ipa(self.folder.name, BASE_INFO)
        for name in ["tsuburu 1.2.3.ipa", "tsuburu#1.ipa", "tsuburu.zip"]:
            with self.subTest(name=name):
                renamed = ipa.rename(Path(self.folder.name) / name)
                with self.assertRaisesRegex(altstore_source.SourceError, "file name"):
                    build(renamed)
                ipa = renamed.rename(ipa)


class CommandLine(unittest.TestCase):
    def test_writes_the_file_and_fails_cleanly(self):
        with tempfile.TemporaryDirectory() as folder:
            ipa = write_ipa(folder, BASE_INFO)
            out = Path(folder) / "altstore-source.json"
            args = [
                "--ipa",
                str(ipa),
                "--tag",
                TAG,
                "--repository",
                REPOSITORY,
                "--date",
                DATE,
                "--output",
                str(out),
            ]
            self.assertEqual(altstore_source.main(args), 0)
            self.assertEqual(
                json.loads(out.read_text())["apps"][0]["versions"][0]["version"],
                "1.2.3",
            )

            stderr = io.StringIO()
            with redirect_stderr(stderr):
                self.assertEqual(
                    altstore_source.main(args[:3] + ["v9.9.9"] + args[4:]), 1
                )
            self.assertIn("9.9.9", stderr.getvalue())

            stderr = io.StringIO()
            unwritable = Path(folder) / "missing" / "altstore-source.json"
            with redirect_stderr(stderr):
                self.assertEqual(altstore_source.main(args[:-1] + [str(unwritable)]), 1)
            self.assertTrue(stderr.getvalue().startswith("altstore-source: "))


if __name__ == "__main__":
    unittest.main()
