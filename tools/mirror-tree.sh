#!/usr/bin/env bash
# Writes the tree the public mirror gets: HEAD of this checkout as
# `git archive` gives it, minus every path .github/mirror-hidden-paths names.
# Tests run on the mirror against that tree, so a test that reads a hidden
# path passes here and fails only there; run them on this tree once before
# pushing main.
#
#   tools/mirror-tree.sh <out-dir>
#
# <out-dir> must be absent or empty. The list is read from HEAD, the way the
# Mirror workflow reads it from its checkout: one literal path per line, blank
# lines and lines starting with '#' skipped.
set -euo pipefail

usage() {
  echo "usage: $0 <out-dir>" >&2
  exit 2
}

[ "$#" -eq 1 ] && [ -n "$1" ] || usage
out="$1"
root="$(cd "$(dirname "$0")/.." && git rev-parse --show-toplevel)"
list=.github/mirror-hidden-paths

if [ -e "$out" ] || [ -L "$out" ]; then
  [ -d "$out" ] && [ ! -L "$out" ] || { echo "$out exists and is not a directory" >&2; exit 1; }
  [ -z "$(ls -A -- "$out")" ] || { echo "$out is not empty" >&2; exit 1; }
else
  mkdir -p -- "$out"
fi

git -C "$root" archive --format=tar HEAD | tar -x -C "$out"

[ -f "$out/$list" ] || { echo "HEAD has no $list" >&2; exit 1; }
hidden=()
while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    '' | '#'*) continue ;;
    # The removal below runs inside <out-dir>; a line that could climb out of
    # it, or that the Mirror workflow refuses, stops here.
    /* | ./* | *//* | *'/./'* | ../* | *'/../'* | */.. | */. | . | .. | *$'\r'* | *[[:space:]] | [[:space:]]*)
      echo "$list: refused line: $(printf '%q' "$line")" >&2
      exit 1
      ;;
  esac
  hidden+=("${line%/}")
done < "$out/$list"
[ "${#hidden[@]}" -gt 0 ] || { echo "$list lists nothing" >&2; exit 1; }

for path in "${hidden[@]}"; do
  rm -rf -- "${out:?}/$path"
done
echo "wrote HEAD $(git -C "$root" rev-parse --short HEAD) without ${#hidden[@]} hidden paths to $out"
