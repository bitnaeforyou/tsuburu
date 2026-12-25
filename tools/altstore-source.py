#!/usr/bin/env python3
"""Writes the AltStore / SideStore source for one release's unsigned IPA.

    python3 -I -B tools/altstore-source.py --ipa dist/tsuburu-X.Y.Z-unsigned.ipa \\
        --tag vX.Y.Z --repository owner/name --date 2026-12-24T00:00:00Z \\
        --output dist/altstore-source.json
    python3 -I -B tools/altstore-source.py --check --ipa dist/tsuburu-X.Y.Z-unsigned.ipa

`--check` runs every check on the IPA itself, and with `--tag` the version
check too, so the iOS build fails on a package this would refuse, not the
release job after every other build.

The release workflow runs this on the IPA it is about to publish, so the
source never drifts from the package: AltStore refuses to install an app
whose bundle identifier, version, build or permissions differ from what the
source says. Readers add the `releases/latest/download/altstore-source.json`
address once, and each release replaces the file behind it.

Only the newest version is listed. AltStore offers the first entry of
`versions` as the update, and older packages stay on their own releases.

Stops (exit 1) on an IPA it cannot describe truthfully: one whose signature
could hold entitlements, whose version is not the tag's, that lacks a key
the source lists, or that is not one app. Also stops on a date, tag or file
name in another shape than the release workflow gives, since AltStore drops
the whole source when one field does not decode.
"""
import argparse
import hashlib
import json
import plistlib
import re
import struct
import sys
import zipfile
import zlib
from datetime import datetime
from xml.parsers.expat import ExpatError
from pathlib import Path, PurePosixPath

SOURCE_NAME = "tsuburu"
SOURCE_IDENTIFIER = "la.tsuburu.source"
DEVELOPER_NAME = "tsuburu"
DESCRIPTION = (
    "A lightweight client for searching and reading hitomi.la. "
    "Unsigned: AltStore or SideStore signs it with your own Apple ID."
)
ICON_PATH = "mobile/src-tauri/icons/icon.png"
REPOSITORY_SHAPE = re.compile(r"^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$")
# The shape `date -u +%Y-%m-%dT%H:%M:%SZ` writes, which AltStore decodes.
DATE_FORMAT = "%Y-%m-%dT%H:%M:%SZ"
DATE_SHAPE = re.compile(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$", re.ASCII)
# Both go into URLs unescaped.
TAG_SHAPE = re.compile(r"^v[0-9A-Za-z.+-]+$")
IPA_NAME_SHAPE = re.compile(r"^[A-Za-z0-9._-]+\.ipa$")
# AltStore reads every Info.plist key with this in its name as a privacy
# permission (VerifyAppOperation.swift, before iOS 16; the iOS 16 pattern is
# narrower). Listing a key the app does not ask for is no error there.
PRIVACY_MARKER = "UsageDescription"
# A signed bundle carries one of these, at any depth: AltStore also reads the
# entitlements of app extensions, and a signed framework means the build was
# not the unsigned one. Its entitlements would then have to be read from the
# signature, which this does not do, and an empty list would no longer be true.
SIGNATURE_FOLDER = "_CodeSignature"
PROVISIONING_PROFILE = "embedded.mobileprovision"
# AltStore reads entitlements from the signature inside the executable, which
# a binary-only signing (`ldid -S`) or a stripped `_CodeSignature` leaves
# behind, so the executables of the app and its extensions are read too.
LC_CODE_SIGNATURE = 0x1D
LOAD_COMMAND = struct.Struct("II")
# Magic as stored -> (byte order, header size) of a single-architecture Mach-O.
THIN_MACH_O = {
    b"\xcf\xfa\xed\xfe": ("<", 32),
    b"\xce\xfa\xed\xfe": ("<", 28),
    b"\xfe\xed\xfa\xcf": (">", 32),
    b"\xfe\xed\xfa\xce": (">", 28),
}
# Magic -> layout of one architecture entry in a universal binary.
FAT_MACH_O = {
    b"\xca\xfe\xba\xbe": struct.Struct(">iiIII"),
    b"\xca\xfe\xba\xbf": struct.Struct(">iiQQII"),
}
# Real universal binaries hold a handful of slices; the bound keeps a crafted
# header from making the reader walk billions of entries.
MAX_ARCHITECTURES = 16
# A newer Xcode linker ad-hoc signs device binaries even with signing off.
# Such a signature carries no entitlements, so `entitlements: []` stays true,
# and AltStore replaces it when it signs. Any other signature is refused.
# Layout from xnu osfmk/kern/cs_blobs.h; the blobs are always big-endian.
SUPERBLOB_MAGIC = 0xFADE0CC0
SUPERBLOB_HEADER = struct.Struct(">III")
BLOB_INDEX = struct.Struct(">II")
CODE_DIRECTORY_MAGIC = 0xFADE0C02
CODE_DIRECTORY_HEADER = struct.Struct(">IIII")
CS_ADHOC = 0x2
CODE_DIRECTORY_SLOTS = {0} | set(range(0x1000, 0x1005))
ENTITLEMENT_SLOTS = {5, 7}


class SourceError(Exception):
    """The IPA or the arguments cannot be described as a source."""


def app_folder(names):
    """Returns the one `Payload/<name>.app/` prefix among the archive's names."""
    apps = {
        "/".join(parts[:2]) + "/"
        for parts in (PurePosixPath(name).parts for name in names)
        if len(parts) > 2 and parts[0] == "Payload" and parts[1].endswith(".app")
    }
    if len(apps) != 1:
        raise SourceError(f"expected one app under Payload/, found {len(apps)}")
    return apps.pop()


def read_member(ipa, name):
    try:
        return ipa.read(name)
    except KeyError as error:
        raise SourceError(f"the IPA has no {name}") from error


def read_plist(ipa, name):
    content = read_member(ipa, name)
    try:
        info = plistlib.loads(content)
    except (plistlib.InvalidFileException, ValueError, ExpatError) as error:
        raise SourceError(f"{name} is not a property list: {error}") from error
    if not isinstance(info, dict):
        raise SourceError(f"{name} is not a dictionary")
    return info


def is_signed(app, names):
    """Says whether any bundle inside `app` carries a signature."""
    for name in names:
        if not name.startswith(app):
            continue
        parts = PurePosixPath(name).parts
        if SIGNATURE_FOLDER in parts or parts[-1] == PROVISIONING_PROFILE:
            return True
    return False


def required(info, key):
    value = info.get(key)
    if not isinstance(value, str) or not value:
        raise SourceError(f"the app's Info.plist has no {key}")
    return value


def bundle_infos(ipa, app, names):
    """Returns the Info.plist of the app and of each `PlugIns/*.appex`, keyed
    by the bundle's folder, the app first."""
    plugins = app + "PlugIns/"
    extensions = sorted(
        name[: -len("Info.plist")]
        for name in names
        if name.startswith(plugins)
        and re.fullmatch(r"[^/]+\.appex/Info\.plist", name[len(plugins) :])
    )
    return {
        folder: read_plist(ipa, folder + "Info.plist") for folder in [app] + extensions
    }


def privacy_permissions(infos):
    """Collects the usage-description keys of the app and its extensions."""
    privacy = {}
    for info in infos.values():
        for key, value in info.items():
            if PRIVACY_MARKER in key and isinstance(value, str):
                privacy[key] = value
    return dict(sorted(privacy.items()))


def thin_code_signature(binary, name):
    """Returns the code signature of the thin Mach-O `binary` (a memoryview),
    or None when it has no LC_CODE_SIGNATURE."""
    layout = THIN_MACH_O.get(bytes(binary[:4]))
    if layout is None:
        raise SourceError(f"{name} is not a Mach-O executable")
    order, header_size = layout
    command_count, commands_size = struct.unpack_from(order + "II", binary, 16)
    end = header_size + commands_size
    offset = header_size
    signature = None
    for _ in range(command_count):
        if offset + LOAD_COMMAND.size > end:
            raise SourceError(f"{name} has truncated load commands")
        command, command_size = struct.unpack_from(order + "II", binary, offset)
        if command_size < LOAD_COMMAND.size:
            raise SourceError(f"{name} has a malformed load command")
        if command == LC_CODE_SIGNATURE:
            # Readers differ on which of two they take, so judging one would
            # leave the other unread.
            if signature is not None:
                raise SourceError(f"{name} has a code signature it cannot read")
            if command_size < LOAD_COMMAND.size + 8:
                raise SourceError(f"{name} has a malformed load command")
            data_offset, data_size = struct.unpack_from(
                order + "II", binary, offset + LOAD_COMMAND.size
            )
            signature = binary[data_offset : data_offset + data_size]
            if len(signature) != data_size:
                raise SourceError(f"{name} has a code signature it cannot read")
        offset += command_size
    return signature


def is_bare_ad_hoc(signature, name):
    """Says whether `signature` is ad-hoc in every code directory and has no
    entitlements slot. Raises SourceError when it cannot be read."""
    unreadable = SourceError(f"{name} has a code signature it cannot read")
    try:
        magic, length, count = SUPERBLOB_HEADER.unpack_from(signature, 0)
        if magic != SUPERBLOB_MAGIC or length > len(signature):
            raise unreadable
        signature = signature[:length]
        if SUPERBLOB_HEADER.size + count * BLOB_INDEX.size > length:
            raise unreadable
        directories = 0
        for index in range(count):
            slot, offset = BLOB_INDEX.unpack_from(
                signature, SUPERBLOB_HEADER.size + index * BLOB_INDEX.size
            )
            if slot in ENTITLEMENT_SLOTS:
                return False
            if slot not in CODE_DIRECTORY_SLOTS:
                continue
            magic, size, _version, flags = CODE_DIRECTORY_HEADER.unpack_from(
                signature, offset
            )
            if (
                magic != CODE_DIRECTORY_MAGIC
                or size < CODE_DIRECTORY_HEADER.size
                or offset + size > length
            ):
                raise unreadable
            if not flags & CS_ADHOC:
                return False
            directories += 1
    except struct.error as error:
        raise unreadable from error
    if directories == 0:
        raise unreadable
    return True


def thin_slices(binary, name):
    """Returns the thin Mach-O slices of `binary`, as views into it."""
    entry = FAT_MACH_O.get(bytes(binary[:4]))
    if entry is None:
        return [binary]
    (count,) = struct.unpack_from(">I", binary, 4)
    if count > MAX_ARCHITECTURES:
        raise SourceError(f"{name} declares {count} architectures")
    slices = []
    for index in range(count):
        fields = entry.unpack_from(binary, 8 + index * entry.size)
        offset, size = fields[2], fields[3]
        thin = binary[offset : offset + size]
        if len(thin) != size:
            raise SourceError(f"{name} is a truncated Mach-O file")
        slices.append(thin)
    return slices


def may_hold_entitlements(binary, name):
    """Says whether the Mach-O `binary`, or any slice of a universal one, has
    a code signature other than a bare ad-hoc one, which could hold
    entitlements that the source would have to list."""
    binary = memoryview(binary)
    try:
        for thin in thin_slices(binary, name):
            signature = thin_code_signature(thin, name)
            if signature is not None and not is_bare_ad_hoc(signature, name):
                return True
        return False
    except struct.error as error:
        raise SourceError(f"{name} is a truncated Mach-O file") from error


def signed_executable(ipa, infos):
    """Returns the first executable of the app or its extensions whose code
    signature could hold entitlements, or None."""
    for folder, info in infos.items():
        name = folder + required(info, "CFBundleExecutable")
        if may_hold_entitlements(read_member(ipa, name), name):
            return name
    return None


def is_release_date(date):
    if not DATE_SHAPE.fullmatch(date):
        return False
    try:
        datetime.strptime(date, DATE_FORMAT)
    except ValueError:
        return False
    return True


def read_app(ipa_path):
    """Returns the app's Info.plist and the privacy keys of the app and its
    extensions, from the IPA at `ipa_path`.

    Raises SourceError when the IPA is not exactly one app, when a bundle or
    an executable in it carries a signature that could hold entitlements, or
    when its file name does not fit a URL.
    """
    if not IPA_NAME_SHAPE.fullmatch(ipa_path.name):
        raise SourceError(f"the IPA file name {ipa_path.name!r} does not fit a URL")
    with zipfile.ZipFile(ipa_path) as ipa:
        names = ipa.namelist()
        app = app_folder(names)
        if is_signed(app, names):
            raise SourceError(
                f"{app} is signed; its entitlements would have to be listed"
            )
        infos = bundle_infos(ipa, app, names)
        signed = signed_executable(ipa, infos)
        if signed is not None:
            raise SourceError(
                f"{signed} carries a code signature; its entitlements would have to be listed"
            )
        return infos[app], privacy_permissions(infos)


def check_ipa(ipa_path, tag=None):
    """Returns the app's Info.plist and privacy keys, as `read_app` does, once
    it also holds every key the source lists and, given `tag`, a version that
    is the tag's.

    Raises SourceError for anything `read_app` refuses, a missing key, a tag
    in another shape than the workflow gives, or a version other than the
    tag's.
    """
    if tag is not None and not TAG_SHAPE.fullmatch(tag):
        raise SourceError(f"tag must be v followed by a version, not {tag!r}")
    info, privacy = read_app(Path(ipa_path))
    version = required(info, "CFBundleShortVersionString")
    for key in ("CFBundleVersion", "CFBundleIdentifier"):
        required(info, key)
    if not info.get("CFBundleDisplayName"):
        required(info, "CFBundleName")
    if tag is not None and tag != f"v{version}":
        raise SourceError(f"the tag {tag} is not the app's version {version}")
    return info, privacy


def build_source(ipa_path, *, tag, repository, date):
    """Returns the source as a dict, for the IPA at `ipa_path` published as
    `tag` on `repository` (owner/name) at `date` (ISO 8601).

    Raises SourceError when the IPA or an executable in it carries a signature
    that could hold entitlements, is not exactly one app, lacks a key the
    source lists, or carries a version other than the tag's, and when the
    date, tag or IPA file name has another shape than the workflow gives.
    """
    if not REPOSITORY_SHAPE.fullmatch(repository):
        raise SourceError(f"repository must be owner/name, not {repository!r}")
    if not is_release_date(date):
        raise SourceError(f"date must be YYYY-MM-DDTHH:MM:SSZ, not {date!r}")
    ipa_path = Path(ipa_path)
    info, privacy = check_ipa(ipa_path, tag)
    version = info["CFBundleShortVersionString"]
    payload = ipa_path.read_bytes()
    download_url = (
        f"https://github.com/{repository}/releases/download/{tag}/{ipa_path.name}"
    )

    entry = {
        "version": version,
        "buildVersion": required(info, "CFBundleVersion"),
        "date": date,
        "downloadURL": download_url,
        "size": len(payload),
        "sha256": hashlib.sha256(payload).hexdigest(),
    }
    if isinstance(info.get("MinimumOSVersion"), str):
        entry["minOSVersion"] = info["MinimumOSVersion"]

    return {
        "name": SOURCE_NAME,
        "identifier": SOURCE_IDENTIFIER,
        "website": f"https://github.com/{repository}",
        "apps": [
            {
                "name": info.get("CFBundleDisplayName")
                or required(info, "CFBundleName"),
                "bundleIdentifier": required(info, "CFBundleIdentifier"),
                "developerName": DEVELOPER_NAME,
                "localizedDescription": DESCRIPTION,
                "iconURL": f"https://raw.githubusercontent.com/{repository}/{tag}/{ICON_PATH}",
                # Older AltStore and SideStore builds read the newest version
                # from the app itself rather than from `versions`.
                "version": entry["version"],
                "versionDate": entry["date"],
                "downloadURL": entry["downloadURL"],
                "size": entry["size"],
                "versions": [entry],
                # The IPA carries no signature beyond a bare ad-hoc one, so
                # nothing in it holds an entitlement for AltStore to compare
                # against this list.
                "appPermissions": {"entitlements": [], "privacy": privacy},
            }
        ],
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--ipa", required=True, type=Path)
    parser.add_argument(
        "--check",
        action="store_true",
        help="only check that the IPA can be described (with --tag, as that "
        "release), and write nothing",
    )
    parser.add_argument("--tag")
    parser.add_argument("--repository", help="owner/name the release is published on")
    parser.add_argument("--date", help="ISO 8601 date of the release")
    parser.add_argument(
        "--output", type=Path, help="file to write; standard output if absent"
    )
    args = parser.parse_args(argv)
    if not args.check and None in (args.tag, args.repository, args.date):
        parser.error("--tag, --repository and --date are required without --check")
    try:
        if args.check:
            check_ipa(args.ipa, args.tag)
            return 0
        source = build_source(
            args.ipa, tag=args.tag, repository=args.repository, date=args.date
        )
        text = json.dumps(source, indent=2, ensure_ascii=False) + "\n"
        if args.output is None:
            sys.stdout.write(text)
        else:
            args.output.write_text(text, encoding="utf-8")
    except (SourceError, OSError, zipfile.BadZipFile) as error:
        print(f"altstore-source: {error}", file=sys.stderr)
        return 1
    # What zipfile raises for an unsupported compression method, an
    # encrypted entry and corrupt deflate data.
    except (NotImplementedError, RuntimeError, zlib.error) as error:
        print(f"altstore-source: cannot read the IPA: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
