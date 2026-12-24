#!/usr/bin/env python3
"""Writes the AltStore / SideStore source for one release's unsigned IPA.

    tools/altstore-source.py --ipa dist/tsuburu-X.Y.Z-unsigned.ipa \\
        --tag vX.Y.Z --repository owner/name --date 2026-12-24T00:00:00Z \\
        --output dist/altstore-source.json

The release workflow runs this on the IPA it is about to publish, so the
source never drifts from the package: AltStore refuses to install an app
whose bundle identifier, version, build or permissions differ from what the
source says. Readers add the `releases/latest/download/altstore-source.json`
address once, and each release replaces the file behind it.

Only the newest version is listed. AltStore offers the first entry of
`versions` as the update, and older packages stay on their own releases.

Stops (exit 1) on an IPA it cannot describe truthfully: one that is signed,
whose version is not the tag's, or that is not one app.
"""
import argparse
import hashlib
import json
import plistlib
import re
import sys
import zipfile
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
# AltStore reads every Info.plist key with this in its name as a privacy
# permission (VerifyAppOperation.swift, before iOS 16; the iOS 16 pattern is
# narrower). Listing a key the app does not ask for is no error there.
PRIVACY_MARKER = "UsageDescription"
# A signed bundle carries one of these. Its entitlements would then have to be
# read from the signature, which this does not do, and an empty list would no
# longer be true.
SIGNATURE_ENTRIES = ("_CodeSignature/", "embedded.mobileprovision")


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


def read_plist(ipa, name):
    try:
        return plistlib.loads(ipa.read(name))
    except (plistlib.InvalidFileException, ValueError) as error:
        raise SourceError(f"{name} is not a property list: {error}") from error


def required(info, key):
    value = info.get(key)
    if not isinstance(value, str) or not value:
        raise SourceError(f"the app's Info.plist has no {key}")
    return value


def privacy_permissions(ipa, app, names):
    """Collects the usage-description keys of the app and its extensions."""
    plists = [app + "Info.plist"] + sorted(
        name
        for name in names
        if name.startswith(app + "PlugIns/")
        and re.fullmatch(r"[^/]+\.appex/Info\.plist", name[len(app + "PlugIns/") :])
    )
    privacy = {}
    for name in plists:
        for key, value in read_plist(ipa, name).items():
            if PRIVACY_MARKER in key and isinstance(value, str):
                privacy[key] = value
    return dict(sorted(privacy.items()))


def build_source(ipa_path, *, tag, repository, date):
    """Returns the source as a dict, for the IPA at `ipa_path` published as
    `tag` on `repository` (owner/name) at `date` (ISO 8601).

    Raises SourceError when the IPA is signed, is not exactly one app, lacks
    a version key, or carries a version other than the tag's.
    """
    if not REPOSITORY_SHAPE.fullmatch(repository):
        raise SourceError(f"repository must be owner/name, not {repository!r}")
    ipa_path = Path(ipa_path)
    with zipfile.ZipFile(ipa_path) as ipa:
        names = ipa.namelist()
        app = app_folder(names)
        if any(
            name.startswith(app + entry)
            for name in names
            for entry in SIGNATURE_ENTRIES
        ):
            raise SourceError(
                f"{app} is signed; its entitlements would have to be listed"
            )
        info = read_plist(ipa, app + "Info.plist")
        privacy = privacy_permissions(ipa, app, names)

    version = required(info, "CFBundleShortVersionString")
    if tag != f"v{version}":
        raise SourceError(f"the tag {tag} is not the app's version {version}")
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
                # The IPA carries no signature, so nothing in it holds an
                # entitlement for AltStore to compare against this list.
                "appPermissions": {"entitlements": [], "privacy": privacy},
            }
        ],
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--ipa", required=True, type=Path)
    parser.add_argument("--tag", required=True)
    parser.add_argument(
        "--repository", required=True, help="owner/name the release is published on"
    )
    parser.add_argument("--date", required=True, help="ISO 8601 date of the release")
    parser.add_argument(
        "--output", type=Path, help="file to write; standard output if absent"
    )
    args = parser.parse_args(argv)
    try:
        source = build_source(
            args.ipa, tag=args.tag, repository=args.repository, date=args.date
        )
    except (SourceError, OSError, zipfile.BadZipFile) as error:
        print(f"altstore-source: {error}", file=sys.stderr)
        return 1
    text = json.dumps(source, indent=2, ensure_ascii=False) + "\n"
    if args.output is None:
        sys.stdout.write(text)
    else:
        args.output.write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
