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
CS_ADHOC = 0x2
CS_LINKER_SIGNED = 0x20000
ENTITLEMENTS_SLOT = 5
DER_ENTITLEMENTS_SLOT = 7
THIN_MAGIC = {32: 0xFEEDFACE, 64: 0xFEEDFACF}


def code_directory(flags):
    return struct.pack(">IIII", 0xFADE0C02, 16, 0x20400, flags)


def blob(magic, content):
    return struct.pack(">II", magic, 8 + len(content)) + content


def code_signature(slots):
    """An embedded signature superblob holding `slots` (slot type -> blob)."""
    offset = 12 + 8 * len(slots)
    index, blobs = b"", b""
    for slot, content in slots.items():
        index += struct.pack(">II", slot, offset + len(blobs))
        blobs += content
    return (
        struct.pack(">III", 0xFADE0CC0, offset + len(blobs), len(slots)) + index + blobs
    )


def mach_o(*commands, order="<", bits=64, signature=b""):
    """A thin Mach-O with one 16-byte load command per entry of `commands`;
    an LC_CODE_SIGNATURE points at `signature`, which follows the commands."""
    header_size = 32 if bits == 64 else 28
    signature_offset = header_size + 16 * len(commands)
    body = b""
    for command in commands:
        payload = b"\0" * 8
        if command == LC_CODE_SIGNATURE:
            payload = struct.pack(order + "II", signature_offset, len(signature))
        body += struct.pack(order + "II", command, 16) + payload
    fields = [THIN_MAGIC[bits], 0x0100000C, 0, 2, len(commands), len(body), 0]
    header = struct.pack(order + "IiiIIII", *fields)
    if bits == 64:
        header += b"\0" * 4
    return header + body + signature


def universal(*slices, bits=32):
    """A universal binary holding `slices`, each at a 64-byte aligned offset."""
    magic, layout = {32: (0xCAFEBABE, ">iiIII"), 64: (0xCAFEBABF, ">iiQQII")}[bits]
    offset = 64 * (1 + (8 + len(slices) * struct.calcsize(layout)) // 64)
    entries, payload = b"", b""
    for binary in slices:
        fields = [0x0100000C, 0, offset + len(payload), len(binary), 6]
        if bits == 64:
            fields.append(0)
        entries += struct.pack(layout, *fields)
        payload += binary + b"\0" * (-len(binary) % 64)
    head = struct.pack(">II", magic, len(slices)) + entries
    return head + b"\0" * (offset - len(head)) + payload


def two_signatures(first, second):
    """A little-endian 64-bit Mach-O with two LC_CODE_SIGNATURE commands, the
    first pointing at `first` and the second at `second`."""
    commands = [(LC_UUID, b"\0" * 8)]
    offset = 32 + 16 * 3
    for signature in (first, second):
        commands.append((LC_CODE_SIGNATURE, struct.pack("<II", offset, len(signature))))
        offset += len(signature)
    body = b"".join(struct.pack("<II", command, 16) + payload for command, payload in commands)
    header = struct.pack("<IiiIIII", THIN_MAGIC[64], 0x0100000C, 0, 2, 3, len(body), 0)
    return header + b"\0" * 4 + body + first + second


ENTITLEMENTS = blob(0xFADE7171, plistlib.dumps({"get-task-allow": True}))
DER_ENTITLEMENTS = blob(0xFADE7172, b"\x70\x00")
# What a newer Xcode linker leaves on a device binary built with signing off.
LINKER_SIGNATURE = code_signature({0: code_directory(CS_ADHOC | CS_LINKER_SIGNED)})
UNSIGNED = mach_o(LC_UUID)
AD_HOC = mach_o(LC_UUID, LC_CODE_SIGNATURE, signature=LINKER_SIGNATURE)
SIGNED = mach_o(
    LC_UUID,
    LC_CODE_SIGNATURE,
    signature=code_signature(
        {0: code_directory(CS_ADHOC), ENTITLEMENTS_SLOT: ENTITLEMENTS}
    ),
)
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

    def assert_refused(self, executable, message):
        ipa = write_ipa(self.folder.name, BASE_INFO, executable=executable)
        with self.assertRaisesRegex(altstore_source.SourceError, message):
            build(ipa)

    def test_refuses_an_executable_with_a_code_signature(self):
        signature = SIGNED[len(mach_o(LC_UUID, LC_CODE_SIGNATURE)) :]

        def signed(**layout):
            return mach_o(LC_UUID, LC_CODE_SIGNATURE, signature=signature, **layout)

        cases = {
            "64-bit little-endian": SIGNED,
            "32-bit little-endian": signed(bits=32),
            "64-bit big-endian": signed(order=">"),
            "32-bit big-endian": signed(order=">", bits=32),
            "universal": universal(UNSIGNED, SIGNED),
            "64-bit universal": universal(UNSIGNED, SIGNED, bits=64),
        }
        for case, executable in cases.items():
            with self.subTest(case=case):
                self.assert_refused(executable, "tsuburu carries a code signature")

    def test_accepts_every_unsigned_layout(self):
        cases = {
            "32-bit little-endian": mach_o(LC_UUID, bits=32),
            "64-bit big-endian": mach_o(LC_UUID, order=">"),
            "32-bit big-endian": mach_o(LC_UUID, order=">", bits=32),
            "64-bit universal": universal(UNSIGNED, UNSIGNED, bits=64),
        }
        for case, executable in cases.items():
            with self.subTest(case=case):
                ipa = write_ipa(self.folder.name, BASE_INFO, executable=executable)
                self.assertEqual(
                    build(ipa)["apps"][0]["appPermissions"]["entitlements"], []
                )

    def test_accepts_an_ad_hoc_signature_without_entitlements(self):
        cases = {
            "linker-signed": AD_HOC,
            "big-endian linker-signed": mach_o(
                LC_UUID, LC_CODE_SIGNATURE, order=">", signature=LINKER_SIGNATURE
            ),
            "universal linker-signed": universal(AD_HOC, UNSIGNED),
            "ad-hoc with requirements and alternate directory": mach_o(
                LC_UUID,
                LC_CODE_SIGNATURE,
                signature=code_signature(
                    {
                        0: code_directory(CS_ADHOC),
                        2: blob(0xFADE0C01, b"\0" * 4),
                        0x1000: code_directory(CS_ADHOC),
                        0x10000: blob(0xFADE0B01, b""),
                    }
                ),
            ),
        }
        for case, executable in cases.items():
            with self.subTest(case=case):
                ipa = write_ipa(
                    self.folder.name,
                    BASE_INFO,
                    extension_entries(executable=AD_HOC),
                    executable=executable,
                )
                self.assertEqual(
                    build(ipa)["apps"][0]["appPermissions"]["entitlements"], []
                )

    def test_refuses_a_signature_that_can_hold_entitlements(self):
        def signed(slots):
            return mach_o(LC_UUID, LC_CODE_SIGNATURE, signature=code_signature(slots))

        cases = {
            "entitlements": signed(
                {0: code_directory(CS_ADHOC), ENTITLEMENTS_SLOT: ENTITLEMENTS}
            ),
            "DER entitlements": signed(
                {0: code_directory(CS_ADHOC), DER_ENTITLEMENTS_SLOT: DER_ENTITLEMENTS}
            ),
            "entitlements before the directory": signed(
                {ENTITLEMENTS_SLOT: ENTITLEMENTS, 0: code_directory(CS_ADHOC)}
            ),
            "not ad-hoc": signed({0: code_directory(0)}),
            "alternate directory not ad-hoc": signed(
                {0: code_directory(CS_ADHOC), 0x1000: code_directory(0)}
            ),
            "universal": universal(AD_HOC, SIGNED),
        }
        for case, executable in cases.items():
            with self.subTest(case=case):
                self.assert_refused(executable, "tsuburu carries a code signature")

    def test_refuses_a_code_signature_it_cannot_read(self):
        directory = code_directory(CS_ADHOC)

        def signed(signature):
            return mach_o(LC_UUID, LC_CODE_SIGNATURE, signature=signature)

        def pointing_past_the_file(binary):
            command = len(mach_o(LC_UUID)) + 8
            return (
                binary[:command] + struct.pack("<II", 64, 4096) + binary[command + 8 :]
            )

        cases = {
            "empty": signed(b""),
            "not a superblob": signed(b"\0" * 64),
            "no code directory": signed(code_signature({2: blob(0xFADE0C01, b"")})),
            "directory of another kind": signed(code_signature({0: ENTITLEMENTS})),
            "index past the blob": signed(
                struct.pack(">III", 0xFADE0CC0, 12, 1) + b"\0" * 8
            ),
            "directory past the blob": signed(
                struct.pack(">III", 0xFADE0CC0, 28, 1)
                + struct.pack(">II", 0, 20)
                + directory[:8]
            ),
            "length past the data": signed(
                struct.pack(">III", 0xFADE0CC0, 4096, 1)
                + struct.pack(">II", 0, 20)
                + directory
            ),
            "data past the file": pointing_past_the_file(AD_HOC),
            "directory shorter than its header": signed(
                code_signature(
                    {0: struct.pack(">IIII", 0xFADE0C02, 0, 0x20400, CS_ADHOC)}
                )
            ),
            "directory one byte short of its header": signed(
                code_signature(
                    {0: struct.pack(">IIII", 0xFADE0C02, 15, 0x20400, CS_ADHOC)}
                )
            ),
            # A reader that takes the last command would see the entitlements.
            "a second signature that holds entitlements": two_signatures(
                LINKER_SIGNATURE,
                code_signature(
                    {0: code_directory(CS_ADHOC), ENTITLEMENTS_SLOT: ENTITLEMENTS}
                ),
            ),
            "two bare ad-hoc signatures": two_signatures(
                LINKER_SIGNATURE, LINKER_SIGNATURE
            ),
        }
        for case, executable in cases.items():
            with self.subTest(case=case):
                self.assert_refused(
                    executable, "tsuburu has a code signature it cannot read"
                )

    def test_an_index_longer_than_its_blob_is_refused_before_it_is_read(self):
        # Filler after the blob reads as index entries of no known slot, so
        # only the count check stops the walk short of the read error.
        signature = (
            struct.pack(">III", 0xFADE0CC0, 36, 0xFFFFFFFF)
            + struct.pack(">II", 0, 20)
            + code_directory(CS_ADHOC)
            + b"\xff" * 64
        )
        with self.assertRaises(altstore_source.SourceError) as refused:
            altstore_source.is_bare_ad_hoc(memoryview(signature), "tsuburu")
        self.assertEqual(
            str(refused.exception), "tsuburu has a code signature it cannot read"
        )
        self.assertIsNone(refused.exception.__cause__)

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

    def test_refuses_a_universal_binary_with_too_many_architectures(self):
        cases = {
            "17 real entries": universal(*[UNSIGNED] * 17),
            "huge count, no entries": struct.pack(">II", 0xCAFEBABE, 0xFFFFFFFF),
            "huge 64-bit count": struct.pack(">II", 0xCAFEBABF, 250_000),
        }
        for case, executable in cases.items():
            with self.subTest(case=case):
                self.assert_refused(executable, "tsuburu declares [0-9]+ architectures")

    def test_accepts_sixteen_architectures(self):
        ipa = write_ipa(
            self.folder.name, BASE_INFO, executable=universal(*[UNSIGNED] * 16)
        )
        self.assertEqual(build(ipa)["apps"][0]["appPermissions"]["entitlements"], [])

    def test_refuses_an_executable_it_cannot_read(self):
        two_commands = mach_o(LC_UUID, LC_UUID)
        zero_size = bytearray(mach_o(LC_UUID))
        struct.pack_into("<I", zero_size, 32 + 4, 0)
        short_commands = bytearray(two_commands)
        struct.pack_into("<I", short_commands, 20, 16)
        cases = {
            "not Mach-O": (b"\0" * 64, "tsuburu is not a Mach-O executable"),
            "truncated": (SIGNED[:40], "tsuburu is a truncated Mach-O file"),
            "missing": (None, "has no Payload/tsuburu.app/tsuburu"),
            "truncated load commands": (
                bytes(short_commands),
                "tsuburu has truncated load commands",
            ),
            "zero-size load command": (
                bytes(zero_size),
                "tsuburu has a malformed load command",
            ),
            "universal slice past the file": (
                # UNSIGNED is padded by 16 bytes, so this cuts into it.
                universal(UNSIGNED)[:-24],
                "tsuburu is a truncated Mach-O file",
            ),
        }
        for case, (executable, message) in cases.items():
            with self.subTest(case=case):
                path = Path(self.folder.name) / "tsuburu-1.2.3-unsigned.ipa"
                with zipfile.ZipFile(path, "w") as ipa:
                    ipa.writestr(
                        "Payload/tsuburu.app/Info.plist", plistlib.dumps(BASE_INFO)
                    )
                    if executable is not None:
                        ipa.writestr("Payload/tsuburu.app/tsuburu", executable)
                with self.assertRaisesRegex(altstore_source.SourceError, message):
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

    def test_check_mode_reads_only_the_ipa(self):
        with tempfile.TemporaryDirectory() as folder:
            ipa = write_ipa(folder, BASE_INFO, executable=AD_HOC)
            self.assertEqual(altstore_source.main(["--check", "--ipa", str(ipa)]), 0)

            ipa = write_ipa(folder, BASE_INFO, executable=SIGNED)
            stderr = io.StringIO()
            with redirect_stderr(stderr):
                self.assertEqual(
                    altstore_source.main(["--check", "--ipa", str(ipa)]), 1
                )
            self.assertIn("tsuburu carries a code signature", stderr.getvalue())

    def test_check_mode_runs_the_key_and_version_checks(self):
        def check(info, *extra):
            with tempfile.TemporaryDirectory() as folder:
                ipa = write_ipa(folder, info)
                stderr = io.StringIO()
                with redirect_stderr(stderr):
                    status = altstore_source.main(["--check", "--ipa", str(ipa), *extra])
                return status, stderr.getvalue()

        self.assertEqual(check(BASE_INFO), (0, ""))
        self.assertEqual(check(BASE_INFO, "--tag", TAG), (0, ""))
        for key in ("CFBundleShortVersionString", "CFBundleVersion", "CFBundleIdentifier"):
            with self.subTest(key=key):
                info = {k: v for k, v in BASE_INFO.items() if k != key}
                status, stderr = check(info)
                self.assertEqual(status, 1)
                self.assertIn(f"has no {key}", stderr)
        nameless = {k: v for k, v in BASE_INFO.items() if k != "CFBundleName"}
        status, stderr = check(nameless)
        self.assertEqual(status, 1)
        self.assertIn("has no CFBundleName", stderr)
        status, stderr = check(BASE_INFO, "--tag", "v9.9.9")
        self.assertEqual(status, 1)
        self.assertIn("the tag v9.9.9 is not the app's version 1.2.3", stderr)
        status, stderr = check(BASE_INFO, "--tag", "1.2.3")
        self.assertEqual(status, 1)
        self.assertIn("tag must be v followed by a version", stderr)

    def test_needs_the_release_arguments_outside_check_mode(self):
        with tempfile.TemporaryDirectory() as folder:
            ipa = write_ipa(folder, BASE_INFO)
            with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                altstore_source.main(["--ipa", str(ipa), "--tag", TAG])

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
