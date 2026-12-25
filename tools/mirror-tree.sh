#!/usr/bin/env bash
# Writes the tree the public mirror gets: HEAD of this checkout as
# `git archive` gives it, minus every path .github/mirror-hidden-paths names
# and the folders that leaves empty.
# Tests run on the mirror against that tree, so a test that reads a hidden
# path passes here and fails only there; run them on this tree once before
# pushing main.
#
#   tools/mirror-tree.sh <out-dir>
#
# <out-dir> must be absent or empty. The list is read from HEAD, the way the
# Mirror workflow reads it from its checkout: a plain file (mode 100644), one
# literal path per line, blank lines and lines starting with '#' skipped.
set -euo pipefail

usage() {
  echo "usage: $0 <out-dir>" >&2
  exit 2
}

[ "$#" -eq 1 ] && [ -n "$1" ] || usage
out="$1"
root="$(cd "$(dirname "$0")/.." && git rev-parse --show-toplevel)"
list=.github/mirror-hidden-paths

# The list is checked before anything is written, so a refused, missing or
# empty list leaves <out-dir> as it was and no unfiltered tree behind.
# A link is refused: `git show` would print its target text as the list, while
# the Mirror workflow reads the file the link points to.
case "$(git -C "$root" ls-tree HEAD -- "$list")" in
  '') echo "HEAD has no $list" >&2; exit 1 ;;
  '100644 blob '*) ;;
  *) echo "HEAD has no $list as a plain file (mode 100644)" >&2; exit 1 ;;
esac
list_text="$(git -C "$root" show "HEAD:$list")"
hidden=()
while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    '' | '#'*) continue ;;
    # The removal below runs inside <out-dir>; a line that could climb out of
    # it, or that the Mirror workflow refuses, stops here.
    glob:* | regex:* | literal:* | *'==>'* | /* | ./* | *//* | *'/./'* | ../* | *'/../'* | */.. | */. | . | .. | \
      *$'\r'* | *[[:space:]] | [[:space:]]*)
      echo "$list: refused line: $(printf '%q' "$line")" >&2
      exit 1
      ;;
  esac
  hidden+=("${line%/}")
done <<< "$list_text"
[ "${#hidden[@]}" -gt 0 ] || { echo "$list lists nothing" >&2; exit 1; }

if [ -e "$out" ] || [ -L "$out" ]; then
  [ -d "$out" ] && [ ! -L "$out" ] || { echo "$out exists and is not a directory" >&2; exit 1; }
  [ -z "$(ls -A -- "$out")" ] || { echo "$out is not empty" >&2; exit 1; }
else
  mkdir -p -- "$out"
fi
out="$(CDPATH= cd -- "$out" && pwd)"

git -C "$root" archive --format=tar HEAD | tar -x -f - -C "$out"

for path in "${hidden[@]}"; do
  rm -rf -- "${out:?}/$path"
done
# git keeps no empty folders, so a folder whose every path is hidden is not on
# the mirror either; `git archive` wrote none, so every empty one is such a folder.
find "$out" -depth -mindepth 1 -type d -empty -delete
echo "wrote HEAD $(git -C "$root" rev-parse --short HEAD) without ${#hidden[@]} hidden paths to $out"
