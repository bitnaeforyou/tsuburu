#!/usr/bin/env bash
# Tests tools/mirror-tree.sh: on a scratch repository that holds every kind of
# hidden path, and on this checkout's HEAD, the listed paths and the folders
# they leave empty are gone and every other tracked file is there; a target
# that is not empty and a line the Mirror workflow refuses are refused.
#
#   tools/testdata/test-mirror-tree.sh
#
# Needs bash, git and tar. Writes only inside a temporary folder.
set -euo pipefail
export LC_ALL=C

here="$(cd "$(dirname "$0")" && pwd)"
checkout="$(cd "$here/../.." && pwd)"
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY
# The scratch repository commits with no configuration from this machine.
# Only there: reads of this checkout keep the user's configuration, which may
# hold the safe.directory a container run needs.
scratch_git() {
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
    GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid \
    GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid \
    git -C "$scratch" "$@"
}

failures=0
pass() { echo "ok: $1"; }
fail() {
  echo "FAIL: $1" >&2
  failures=$((failures + 1))
}

# Every file tracked at HEAD of $1 must be in $2 unless .github/mirror-hidden-paths
# of $1 lists it (itself or a folder above it), and then it must not be.
check_tree() {
  local repo="$1" out="$2" name="$3" path line listed hidden_match bad=0
  local -a hidden=()
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in '' | '#'*) continue ;; esac
    hidden+=("${line%/}")
  done < <(git -C "$repo" show HEAD:.github/mirror-hidden-paths)
  while IFS= read -r path; do
    hidden_match=
    for listed in "${hidden[@]}"; do
      case "$path" in "$listed" | "$listed"/*) hidden_match=1 ;; esac
    done
    if [ -n "$hidden_match" ]; then
      [ ! -e "$out/$path" ] || { echo "  still there: $path" >&2; bad=1; }
    else
      [ -e "$out/$path" ] || [ -L "$out/$path" ] || { echo "  missing: $path" >&2; bad=1; }
    fi
  done < <(git -C "$repo" ls-tree -r --name-only HEAD)
  for listed in "${hidden[@]}"; do
    [ ! -e "$out/$listed" ] || { echo "  still there: $listed" >&2; bad=1; }
  done
  if [ "$bad" -eq 0 ]; then pass "$name"; else fail "$name"; fi
}

scratch="$root/scratch"
mkdir -p "$scratch/tools" "$scratch/.github" "$scratch/.claude" "$scratch/docs/plans" \
  "$scratch/docs/superpowers/plans" "$scratch/docs/superpowers-kept" "$scratch/docs/images" \
  "$scratch/drafts/old" "$scratch/web/src"
cp "$checkout/tools/mirror-tree.sh" "$scratch/tools/mirror-tree.sh"
for file in CLAUDE.md CLAUDE.md.kept .claude/settings.json docs/plans/a.md docs/superpowers/plans/b.md \
  docs/superpowers-kept/c.md docs/images/d.txt drafts/old/g.md drafts/h.md paseo.json web/src/e.ts README.md; do
  echo "$file" > "$scratch/$file"
done
# A folder listed without its slash goes whole, as in the Mirror workflow.
# docs/images/ is not on the real list and paseo.json is left off this one,
# so a script holding its own copy of the real list fails. Every path under
# drafts/ is listed, so drafts/ itself must go too. The last line has no
# newline.
base_list="$(printf '# the paths\n\n%s\n' CLAUDE.md .claude/ docs/plans docs/superpowers/ drafts/old/ drafts/h.md)"
printf '%s\n%s' "$base_list" docs/images/ > "$scratch/.github/mirror-hidden-paths"
scratch_git -c init.defaultBranch=main init -q
scratch_git add -A
scratch_git commit -q -m "chore: scratch"

"$scratch/tools/mirror-tree.sh" "$root/scratch-out" > /dev/null
check_tree "$scratch" "$root/scratch-out" "scratch repository: hidden paths gone, the rest there"
for kept in CLAUDE.md.kept docs/superpowers-kept/c.md paseo.json web/src/e.ts README.md .github/mirror-hidden-paths; do
  [ -f "$root/scratch-out/$kept" ] || fail "scratch repository: $kept kept"
done
if [ ! -e "$root/scratch-out/drafts" ] && [ -z "$(find "$root/scratch-out" -type d -empty)" ]; then
  pass "a folder left empty is gone"
else
  fail "a folder left empty is gone"
fi

mkdir "$root/elsewhere"
(cd "$root/elsewhere" && "$scratch/tools/mirror-tree.sh" relative-out > /dev/null)
check_tree "$scratch" "$root/elsewhere/relative-out" "a relative target from another folder"

# Uncommitted changes are not HEAD and stay out.
echo uncommitted > "$scratch/web/src/f.ts"
"$scratch/tools/mirror-tree.sh" "$root/scratch-head" > /dev/null
if [ ! -e "$root/scratch-head/web/src/f.ts" ]; then pass "an uncommitted file stays out"; else fail "an uncommitted file stays out"; fi

mkdir "$root/empty"
"$scratch/tools/mirror-tree.sh" "$root/empty" > /dev/null
if [ -f "$root/empty/README.md" ]; then pass "an empty target is used"; else fail "an empty target is used"; fi

mkdir "$root/full"
echo keep > "$root/full/keep.txt"
if "$scratch/tools/mirror-tree.sh" "$root/full" 2> "$root/err"; then
  fail "a non-empty target is refused"
elif grep -q "is not empty" "$root/err" && [ "$(ls -A "$root/full")" = keep.txt ]; then
  pass "a non-empty target is refused and left as it was"
else
  fail "a non-empty target is refused and left as it was"
fi

echo file > "$root/a-file"
if "$scratch/tools/mirror-tree.sh" "$root/a-file" 2> /dev/null; then
  fail "a file as target is refused"
else
  pass "a file as target is refused"
fi

# A line that could climb out of the target, and the patterns and renames the
# Mirror workflow refuses, stop the script.
for bad in 'docs/../tools/' 'glob:docs/*' 'regex:^docs/' 'literal:docs/plans' 'docs/plans/==>notes/'; do
  printf '%s\n%s\n' "$base_list" "$bad" > "$scratch/.github/mirror-hidden-paths"
  scratch_git commit -q -am "chore: a refused line"
  if "$scratch/tools/mirror-tree.sh" "$root/refused" 2> "$root/err"; then
    fail "the line $bad is refused"
  elif grep -q "refused line" "$root/err"; then
    pass "the line $bad is refused"
  else
    fail "the line $bad is refused"
  fi
  rm -rf "$root/refused"
done

"$checkout/tools/mirror-tree.sh" "$root/checkout-out" > /dev/null
check_tree "$checkout" "$root/checkout-out" "this checkout: hidden paths gone, the rest there"

if [ "$failures" -ne 0 ]; then
  echo "$failures case(s) failed" >&2
  exit 1
fi
echo "all cases passed"
