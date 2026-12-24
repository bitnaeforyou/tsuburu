#!/usr/bin/env python3
"""Tests for tools/altstore-source.py on IPAs built here from fixture plists,
and for tools/latest-release.py, which decides whether that release becomes
latest. Both run here so the one CI step and the release step cover both.

    python3 -I -B tools/testdata/test_altstore_source.py

Nothing reaches the network; every IPA is written to a temporary folder.
"""
import importlib.util
import io
import json
import plistlib
import struct
import sys
import tempfile
import unittest
import zipfile
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

TOOLS = Path(__file__).resolve().parent.parent
# Bytecode beside the script would record its absolute path, and a stray
# tools/__pycache__ is easy to commit.
sys.dont_write_bytecode = True


def load(module_name, file_name):
    spec = importlib.util.spec_from_file_location(module_name, TOOLS / file_name)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


altstore_source = load("altstore_source", "altstore-source.py")
latest_release = load("latest_release", "latest-release.py")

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


LC_UUID = 0x1B
LC_CODE_SIGNATURE = 0x1D


def mach_o(*commands):
    """A 64-bit little-endian Mach-O header with one 16-byte load command
    per entry of `commands`."""
    body = b"".join(struct.pack("<II", command, 16) + b"\0" * 8 for command in commands)
    header = struct.pack(
        "<IiiIIIII", 0xFEEDFACF, 0x0100000C, 0, 2, len(commands), len(body), 0, 0
    )
    return header + body


def universal(*slices):
    """A universal binary holding `slices`, each at a 64-byte aligned offset."""
    offset = 64
    entries, payload = b"", b""
    for binary in slices:
        entries += struct.pack(
            ">iiIII", 0x0100000C, 0, offset + len(payload), len(binary), 6
        )
        payload += binary + b"\0" * (-len(binary) % 64)
    head = struct.pack(">II", 0xCAFEBABE, len(slices)) + entries
    return head + b"\0" * (offset - len(head)) + payload


UNSIGNED = mach_o(LC_UUID)
SIGNED = mach_o(LC_UUID, LC_CODE_SIGNATURE)
EXTENSION = "Payload/tsuburu.app/PlugIns/share.appex/"


def extension_entries(info=None, executable=UNSIGNED):
    """The entries of an unsigned share extension, with `info` added to its
    Info.plist."""
    plist = dict({"CFBundleExecutable": "share"}, **(info or {}))
    return {
        EXTENSION + "Info.plist": plistlib.dumps(plist),
        EXTENSION + "share": executable,
    }


def write_ipa(folder, info, extra=None, binary_plist=True, executable=UNSIGNED):
    """Writes Payload/tsuburu.app with `info` as its Info.plist, plus `extra`
    entries (archive path -> bytes), and returns the IPA's path."""
    path = Path(folder) / "tsuburu-1.2.3-unsigned.ipa"
    fmt = plistlib.FMT_BINARY if binary_plist else plistlib.FMT_XML
    with zipfile.ZipFile(path, "w") as ipa:
        ipa.writestr("Payload/tsuburu.app/Info.plist", plistlib.dumps(info, fmt=fmt))
        ipa.writestr("Payload/tsuburu.app/tsuburu", executable)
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
        ipa = write_ipa(
            self.folder.name,
            BASE_INFO,
            extension_entries({"NSMicrophoneUsageDescription": "Listen."}),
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

    def test_refuses_an_executable_with_a_code_signature(self):
        big_endian = (
            struct.pack(">IiiIIII", 0xFEEDFACE, 18, 0, 2, 1, 16, 0)
            + struct.pack(">II", LC_CODE_SIGNATURE, 16)
            + b"\0" * 8
        )
        cases = {
            "app": SIGNED,
            "universal app": universal(UNSIGNED, SIGNED),
            "big-endian app": big_endian,
        }
        for case, executable in cases.items():
            with self.subTest(case=case):
                ipa = write_ipa(self.folder.name, BASE_INFO, executable=executable)
                with self.assertRaisesRegex(
                    altstore_source.SourceError, "tsuburu carries a code signature"
                ):
                    build(ipa)

    def test_refuses_an_extension_executable_with_a_code_signature(self):
        ipa = write_ipa(
            self.folder.name, BASE_INFO, extension_entries(executable=SIGNED)
        )
        with self.assertRaisesRegex(
            altstore_source.SourceError, "share.appex/share carries a code signature"
        ):
            build(ipa)

    def test_accepts_unsigned_universal_and_extension_executables(self):
        ipa = write_ipa(
            self.folder.name,
            BASE_INFO,
            extension_entries(),
            executable=universal(UNSIGNED, UNSIGNED),
        )
        self.assertEqual(build(ipa)["apps"][0]["appPermissions"]["entitlements"], [])

    def test_refuses_an_executable_it_cannot_read(self):
        cases = {
            "not Mach-O": b"\0" * 64,
            "truncated": SIGNED[:40],
            "missing": None,
        }
        for case, executable in cases.items():
            with self.subTest(case=case):
                path = Path(self.folder.name) / "tsuburu-1.2.3-unsigned.ipa"
                with zipfile.ZipFile(path, "w") as ipa:
                    ipa.writestr(
                        "Payload/tsuburu.app/Info.plist", plistlib.dumps(BASE_INFO)
                    )
                    if executable is not None:
                        ipa.writestr("Payload/tsuburu.app/tsuburu", executable)
                with self.assertRaisesRegex(altstore_source.SourceError, "tsuburu"):
                    build(path)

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
        for date in [
            "2026-12-24",
            "2026-12-24T00:00:00+09:00",
            "yesterday",
            "2026-13-01T00:00:00Z",
            "2026-02-30T00:00:00Z",
            "２０２６-12-24T00:00:00Z",
        ]:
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

    def test_reports_an_archive_it_cannot_read(self):
        # Patched in the archive after writing: zipfile has no way to write
        # an encrypted entry or an unknown method, and corrupt deflate data
        # only appears once the bytes are changed.
        def unknown_method(data):
            entry = data.index(b"PK\x01\x02")
            return data[: entry + 10] + struct.pack("<H", 99) + data[entry + 12 :]

        def encrypted(data):
            entry = data.index(b"PK\x01\x02")
            (flags,) = struct.unpack_from("<H", data, entry + 8)
            return data[: entry + 8] + struct.pack("<H", flags | 1) + data[entry + 10 :]

        def corrupt_deflate(data):
            start = 30 + len("Payload/tsuburu.app/Info.plist")
            return data[:start] + b"\xff" * 8 + data[start + 8 :]

        for case, patch in {
            "unknown compression method": unknown_method,
            "encrypted entry": encrypted,
            "corrupt deflate data": corrupt_deflate,
        }.items():
            with self.subTest(case=case), tempfile.TemporaryDirectory() as folder:
                path = Path(folder) / "tsuburu-1.2.3-unsigned.ipa"
                with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as ipa:
                    ipa.writestr(
                        "Payload/tsuburu.app/Info.plist", plistlib.dumps(BASE_INFO)
                    )
                path.write_bytes(patch(path.read_bytes()))
                args = ["--ipa", str(path), "--tag", TAG]
                args += ["--repository", REPOSITORY, "--date", DATE]
                stderr = io.StringIO()
                with redirect_stderr(stderr):
                    self.assertEqual(altstore_source.main(args), 1)
                self.assertTrue(
                    stderr.getvalue().startswith(
                        "altstore-source: cannot read the IPA: "
                    )
                )
                self.assertEqual(len(stderr.getvalue().splitlines()), 1)


class LatestRelease(unittest.TestCase):
    PUBLISHED = ["v0.6.19", "v0.6.20", "corpus"]

    def test_first_release_with_this_workflow_becomes_latest(self):
        self.assertTrue(latest_release.is_latest("v0.6.21", self.PUBLISHED))

    def test_first_release_of_the_repository_becomes_latest(self):
        self.assertTrue(latest_release.is_latest("v0.1.0", []))

    def test_hotfix_after_an_unpublished_higher_tag_becomes_latest(self):
        # v0.7.0 was tagged but its build failed, so it has no release and
        # is not among the published tags.
        published = self.PUBLISHED + ["v0.6.21"]
        self.assertTrue(latest_release.is_latest("v0.6.22", published))

    def test_rerun_of_the_latest_release_stays_latest(self):
        published = self.PUBLISHED + ["v0.6.21"]
        self.assertTrue(latest_release.is_latest("v0.6.21", published))

    def test_older_tag_released_out_of_order_does_not_become_latest(self):
        published = self.PUBLISHED + ["v0.6.22"]
        self.assertFalse(latest_release.is_latest("v0.6.21", published))

    def test_versions_compare_by_number(self):
        self.assertTrue(latest_release.is_latest("v0.6.10", ["v0.6.9"]))
        self.assertFalse(latest_release.is_latest("v0.6.9", ["v0.6.10"]))
        self.assertTrue(latest_release.is_latest("v1.0.0", ["v0.99.99"]))

    def test_suffix_tags_take_no_part(self):
        published = self.PUBLISHED + ["v0.7.0-rc1", "v0.7.0rc1"]
        self.assertTrue(latest_release.is_latest("v0.7.0", published))
        for tag in ["v0.7.1-rc1", "v0.7.1+build", "v0.7", "v0.7.1.1", "0.7.1"]:
            with self.subTest(tag=tag):
                self.assertFalse(latest_release.is_latest(tag, published))

    def test_command_line_reads_published_tags_and_prints_the_answer(self):
        for tag, expected in [("v0.6.21", "true\n"), ("v0.6.19", "false\n")]:
            with self.subTest(tag=tag):
                stdout = io.StringIO()
                with redirect_stdout(stdout):
                    code = latest_release.main(
                        [tag], stdin=io.StringIO("v0.6.20\n\n  corpus  \nv0.6.19\n")
                    )
                self.assertEqual(code, 0)
                self.assertEqual(stdout.getvalue(), expected)


if __name__ == "__main__":
    unittest.main()
