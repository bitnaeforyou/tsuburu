#!/usr/bin/env python3
"""Says whether the tag being released becomes the repository's latest release.

    gh api "repos/$GITHUB_REPOSITORY/releases" --paginate \\
        --jq '.[] | select((.draft or .prerelease) | not) | .tag_name' \\
      | python3 -I -B tools/latest-release.py "$GITHUB_REF_NAME"

Reads the tags of the published releases, one per line, and prints `true` or
`false` for the release action's `make_latest`.

Published releases rather than git tags: a tag whose build failed has no
release, and must not keep a later, lower hotfix from becoming latest. The
release workflow runs before its own release is published, so the tag being
released counts too. Only `vX.Y.Z` tags take part, compared by number, so a
suffixed tag such as `v0.7.0-rc1` neither becomes latest nor outranks the
final `v0.7.0`, and a re-run of the latest release keeps it latest.
"""
import argparse
import re
import sys

RELEASE_TAG = re.compile(r"v([0-9]+)\.([0-9]+)\.([0-9]+)")


def release_version(tag):
    """Returns (X, Y, Z) for a `vX.Y.Z` tag, None for any other name."""
    match = RELEASE_TAG.fullmatch(tag)
    if match is None:
        return None
    return tuple(int(part) for part in match.groups())


def is_latest(tag, published_tags):
    """Says whether `tag` is a `vX.Y.Z` tag at least as high as every
    `vX.Y.Z` tag among `published_tags`."""
    version = release_version(tag)
    if version is None:
        return False
    published = (release_version(name) for name in published_tags)
    return all(version >= other for other in published if other is not None)


def main(argv=None, stdin=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("tag", help="the tag being released")
    args = parser.parse_args(argv)
    lines = (stdin or sys.stdin).read().splitlines()
    published_tags = [line.strip() for line in lines if line.strip()]
    print("true" if is_latest(args.tag, published_tags) else "false")
    return 0


if __name__ == "__main__":
    sys.exit(main())
