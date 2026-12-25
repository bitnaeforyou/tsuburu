#!/usr/bin/env bash
# Dry runs of tools/sign-corpus.sh and of the corpus and source checks in
# tools/publish-release.sh, against a stub `gh` that keeps a fake `corpus`
# release in a temporary folder, with a throwaway key. Nothing reaches the
# network or a real key: HOME is a temporary folder, GH_TOKEN is empty,
# GH_HOST names no host, and the stub is checked to be the `gh` on PATH.
#
#   tools/testdata/dry-run-sign-corpus.sh
#
# Needs bash, git, jq, openssl with Ed25519, and sha256sum or shasum. Prints each
# case with its exit code and last lines, and exits non-zero if any case did
# not end as expected.
set -euo pipefail
export LC_ALL=C

here="$(cd "$(dirname "$0")" && pwd)"
real_tools="$(dirname "$here")"
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT

export HOME="$root/home"
export GH_TOKEN=
export GH_HOST=stub.invalid
export TSUBURU_SIGNING_DIR="$root/keys"
export STUB="$root/stub"
mkdir -p "$HOME" "$TSUBURU_SIGNING_DIR" "$root/bin" "$root/fixtures"
# The checkouts made into git repositories below commit as this, with no
# configuration from this machine, and git acts only on the folder it is
# pointed at, also when this runs from a git hook that exports GIT_DIR.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY \
  GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_NAMESPACE GIT_CONFIG_PARAMETERS GIT_CONFIG_COUNT \
  GIT_TEMPLATE_DIR XDG_CONFIG_HOME
export GIT_CONFIG_GLOBAL=/dev/null
export GIT_CONFIG_NOSYSTEM=1 GIT_AUTHOR_NAME=dry-run GIT_AUTHOR_EMAIL=dry-run@stub.invalid
export GIT_COMMITTER_NAME=dry-run GIT_COMMITTER_EMAIL=dry-run@stub.invalid

# sign writes the list it uploads into tools/corpus of the checkout it runs
# from. Every case runs from a copy of the checkout, without the list this
# checkout records, and the checkout's own tools/corpus is checked unchanged
# at the end.
real_corpus_state() {
  ls -la "$real_tools/corpus" 2> /dev/null || true
  { cat "$real_tools/corpus/SHA256SUMS" "$real_tools/corpus/SHA256SUMS.sig" 2> /dev/null || true; } | cksum
}
real_corpus_before="$(real_corpus_state)"
# Copies the checkout's tools and signed.rs into folder $1.
copy_checkout() {
  mkdir -p "$1/crates/tsuburu-update/src"
  cp -R "$real_tools" "$1/tools"
  rm -rf "$1/tools/corpus"
  cp "$real_tools/../crates/tsuburu-update/src/signed.rs" "$1/crates/tsuburu-update/src/signed.rs"
}
copy_checkout "$root/repo"
tools="$root/repo/tools"
anchor="$tools/corpus"

openssl genpkey -algorithm ed25519 -out "$TSUBURU_SIGNING_DIR/releases.key" 2> /dev/null || {
  echo "this openssl cannot make an Ed25519 key: $(command -v openssl); put one that can (OpenSSL 3) first on PATH" >&2
  exit 1
}
openssl pkey -in "$TSUBURU_SIGNING_DIR/releases.key" -pubout -out "$TSUBURU_SIGNING_DIR/releases.pub"
# verify checks with the app's key unless told otherwise; told here, except in
# the cases that check the app's key itself.
export TSUBURU_TEST_PUBLISHER_PEM="$TSUBURU_SIGNING_DIR/releases.pub"

sha256_of() {
  local sum
  if command -v sha256sum > /dev/null; then
    sum="$(sha256sum "$1")"
  else
    sum="$(shasum -a 256 "$1")"
  fi
  printf '%s\n' "${sum%% *}"
}

cat > "$root/bin/gh" << 'STUB_GH'
#!/usr/bin/env bash
# A fake GitHub holding one release, `corpus`, as files in $STUB/assets.
#   $STUB/digests/<name>  the digest the listing reports instead ("none": null)
#   $STUB/states/<name>   the state the listing reports instead of uploaded
#   $STUB/corrupt/<name>  what a download of <name> gives instead
#   $STUB/duplicate       a name the listing reports twice
#   $STUB/cap             how many assets the release itself names, at most
#   $STUB/skip/<name>     left out of a download
#   $STUB/hide/<name>     left out of the page listing, still named by the release
#   $STUB/fail-pages      the page listing prints one asset, then gh exits 1
#   $STUB/fail-pages-from the page listing fails like that from this call on
#   $STUB/fail-upload     an upload fails: "none" uploads nothing, "first" only
#                         the first file, "after" both, and gh then exits 1
set -euo pipefail
echo "gh $*" >> "$STUB/calls.log"
mkdir -p "$STUB/assets"

sha() {
  if command -v sha256sum > /dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

asset_json() {
  local name="$1" file="$STUB/assets/$1" digest state
  digest="sha256:$(sha "$file")"
  [ -f "$STUB/digests/$name" ] && digest="$(cat "$STUB/digests/$name")"
  state=uploaded
  [ -f "$STUB/states/$name" ] && state="$(cat "$STUB/states/$name")"
  jq -n --arg name "$name" --arg digest "$digest" --arg state "$state" --argjson size "$(wc -c < "$file")" \
    '{name: $name, digest: (if $digest == "none" then null else $digest end), state: $state, size: $size,
      browser_download_url: ("https://github.com/stub/stub/releases/download/corpus/" + $name)}'
}

# Every asset as a JSON array, leaving out the names in $STUB/hide when $1 is
# "pages".
assets_json() {
  {
    for file in "$STUB/assets"/*; do
      [ -e "$file" ] || continue
      [ "${1:-}" = pages ] && [ -e "$STUB/hide/$(basename "$file")" ] && continue
      asset_json "$(basename "$file")"
    done
    [ -f "$STUB/duplicate" ] && asset_json "$(cat "$STUB/duplicate")"
    true
  } | jq -s .
}

# The release, naming its assets up to $STUB/cap.
release_json() {
  local cap=1000000
  [ -f "$STUB/cap" ] && cap="$(cat "$STUB/cap")"
  assets_json | jq --argjson cap "$cap" '{id: 42, tag_name: "corpus", assets: .[:$cap]}'
}

case "${1:-} ${2:-}" in
  "api repos/stub/corpus/releases/tags/corpus")
    shift 2
    [ "${1:-}" = --jq ] || { echo "stub gh: api without --jq" >&2; exit 97; }
    release_json | jq -r "$2"
    ;;
  "api --paginate")
    shift 2
    [ "${1:-}" = "repos/stub/corpus/releases/42/assets?per_page=100" ] || { echo "stub gh: api --paginate $*" >&2; exit 97; }
    [ "${2:-}" = --jq ] || { echo "stub gh: api without --jq" >&2; exit 97; }
    if [ -f "$STUB/fail-pages" ] \
      || { [ -f "$STUB/fail-pages-from" ] && [ "$(grep -c '^gh api --paginate' "$STUB/calls.log")" -ge "$(cat "$STUB/fail-pages-from")" ]; }; then
      assets_json pages | jq -r "$3" | sed -n 1p
      echo "stub gh: the listing broke off" >&2
      exit 1
    fi
    assets_json pages | jq -r "$3"
    ;;
  "release download")
    shift 2
    [ "$1" = corpus ] || exit 97
    shift
    patterns=() dir= clobber=
    while [ $# -gt 0 ]; do
      case "$1" in
        --repo) [ "$2" = stub/corpus ] || exit 97; shift 2 ;;
        -p) patterns+=("$2"); shift 2 ;;
        -D) dir="$2"; shift 2 ;;
        --clobber) clobber=1; shift ;;
        *) echo "stub gh: unexpected $1" >&2; exit 97 ;;
      esac
    done
    [ -n "$dir" ] || exit 97
    mkdir -p "$dir"
    found=
    for file in "$STUB/assets"/*; do
      [ -e "$file" ] || continue
      name="$(basename "$file")"
      [ -e "$STUB/skip/$name" ] && continue
      for pattern in "${patterns[@]}"; do
        # shellcheck disable=SC2053 # a glob, as gh takes it
        [[ "$name" == $pattern ]] || continue
        [ -e "$dir/$name" ] && [ -z "$clobber" ] && { echo "stub gh: $name exists" >&2; exit 1; }
        if [ -f "$STUB/corrupt/$name" ]; then cp "$STUB/corrupt/$name" "$dir/$name"; else cp "$file" "$dir/$name"; fi
        found=1
      done
    done
    [ -n "$found" ] || { echo "stub gh: no assets match" >&2; exit 1; }
    ;;
  "release upload")
    shift 2
    [ "$1" = corpus ] || exit 97
    shift
    files=()
    while [ $# -gt 0 ]; do
      case "$1" in
        --repo) [ "$2" = stub/corpus ] || exit 97; shift 2 ;;
        --clobber) shift ;;
        -*) echo "stub gh: unexpected $1" >&2; exit 97 ;;
        *) files+=("$1"); shift ;;
      esac
    done
    for file in "${files[@]}"; do
      case "$file" in */*) echo "stub gh: uploads a path: $file" >&2; exit 97 ;; esac
    done
    fail=
    [ -f "$STUB/fail-upload" ] && fail="$(cat "$STUB/fail-upload")"
    case "$fail" in
      none) files=() ;;
      first) files=("${files[0]}") ;;
    esac
    for file in ${files[@]+"${files[@]}"}; do
      cp "$file" "$STUB/assets/$file"
    done
    [ -z "$fail" ] || { echo "stub gh: the upload failed ($fail uploaded)" >&2; exit 1; }
    ;;
  *)
    echo "stub gh: refuses $*" >&2
    exit 97
    ;;
esac
STUB_GH
chmod +x "$root/bin/gh"
export PATH="$root/bin:$PATH"
[ "$(command -v gh)" = "$root/bin/gh" ] || { echo "the stub is not the gh on PATH" >&2; exit 1; }
echo "gh on PATH: $(command -v gh) (stub); GH_HOST=$GH_HOST; GH_TOKEN empty; HOME=$HOME"

# A shard file the way export-corpus names one: its range, and the first 16
# hex digits of the SHA-256 of its bytes. Prints the name.
make_shard() {
  local n="$1" text="$2" tmp="$root/fixtures/tmp" sum name
  printf '%s\n' "$text" > "$tmp"
  sum="$(sha256_of "$tmp")"
  name="dialogue-$((n * 100000))-$((n * 100000 + 99999))-${sum:0:16}.tsd"
  mv "$tmp" "$root/fixtures/$name"
  printf '%s\n' "$name"
}

A="$(make_shard 0 'shard a')"
B="$(make_shard 1 'shard b')"
C="$(make_shard 2 'shard c')"
D="$(make_shard 3 'shard d')"

# A fresh release holding the named shards, and nothing else.
release() {
  rm -rf "$STUB" "$anchor"
  mkdir -p "$STUB/assets" "$STUB/digests" "$STUB/states" "$STUB/corrupt" "$STUB/skip" "$STUB/hide"
  : > "$STUB/calls.log"
  local name
  for name in "$@"; do cp "$root/fixtures/$name" "$STUB/assets/$name"; done
}

# The list sign-corpus.sh should write for the named shards.
expected_list() {
  local name
  for name in "$@"; do printf '%s  %s\n' "$(sha256_of "$root/fixtures/$name")" "$name"; done | sort -k 2
}

# Writes list text $2 and its signature with the throwaway key into folder $1.
signed_pair_into() {
  mkdir -p "$1"
  printf '%s' "$2" > "$1/SHA256SUMS"
  openssl pkeyutl -sign -inkey "$TSUBURU_SIGNING_DIR/releases.key" -rawin \
    -in "$1/SHA256SUMS" -out "$1/SHA256SUMS.sig"
}

# Puts list text $1 on the release, signed with the throwaway key.
put_signed_list() {
  signed_pair_into "$STUB/assets" "$1"
}

# Records list text $1, signed, as the anchor in tools/corpus of the copy, or
# of the checkout folder $2.
put_signed_anchor() {
  signed_pair_into "${2:-$root/repo}/tools/corpus" "$1"
}

# Records the release's list and signature as the anchor in tools/corpus of
# the copy, or of the checkout folder $1.
anchor_release_list() {
  local dir="${1:-$root/repo}/tools/corpus"
  mkdir -p "$dir"
  cp "$STUB/assets/SHA256SUMS" "$STUB/assets/SHA256SUMS.sig" "$dir/"
}

anchor_is_release_list() {
  cmp -s "$anchor/SHA256SUMS" "$STUB/assets/SHA256SUMS" && cmp -s "$anchor/SHA256SUMS.sig" "$STUB/assets/SHA256SUMS.sig"
}

no_anchor() {
  [ ! -e "$anchor/SHA256SUMS" ] && [ ! -e "$anchor/SHA256SUMS.sig" ]
}

# Dates the anchor back, so anchor_untouched can tell whether a run wrote it.
# A missing anchor is left missing, and anchor_untouched then fails.
age_anchor() {
  [ -f "$anchor/SHA256SUMS" ] && touch -t 200001010000 "$anchor/SHA256SUMS"
  [ -f "$anchor/SHA256SUMS.sig" ] && touch -t 200001010000 "$anchor/SHA256SUMS.sig"
  touch -t 200001010001 "$root/anchor-mark"
}

anchor_untouched() {
  [ -f "$anchor/SHA256SUMS" ] && [ -f "$anchor/SHA256SUMS.sig" ] \
    && [ -z "$(find "$anchor" -type f -newer "$root/anchor-mark")" ]
}

shards_fetched() {
  grep -qF -- '-p *.tsd' "$STUB/calls.log"
}

prints_commit_steps() {
  grep -qF "git -C $root/repo add tools/corpus/SHA256SUMS tools/corpus/SHA256SUMS.sig" "$root/out" \
    && grep -qF "git -C $root/repo commit -m \"chore(corpus): record the signed corpus list\" -- tools/corpus/SHA256SUMS tools/corpus/SHA256SUMS.sig" "$root/out"
}

# The adoption commands, for the copy at $root/repo.
takes_release_pair() {
  grep -qF -- "-D $root/repo/tools/corpus --clobber" "$root/out" \
    && grep -q "sign-corpus.sh verify stub/corpus" "$root/out" && prints_commit_steps
}

no_gh_calls() {
  [ ! -s "$STUB/calls.log" ]
}

release_list_verifies() {
  openssl pkeyutl -verify -pubin -inkey "$TSUBURU_SIGNING_DIR/releases.pub" -rawin \
    -in "$STUB/assets/SHA256SUMS" -sigfile "$STUB/assets/SHA256SUMS.sig" > /dev/null 2>&1
}

uploads() {
  grep -c '^gh release upload' "$STUB/calls.log" || true
}

nothing_fetched_or_uploaded() {
  ! grep -q '^gh release download' "$STUB/calls.log" && [ "$(uploads)" -eq 0 ]
}

failures=0
# Runs "$@", expecting exit code $expect, and prints the case, the code and
# the last lines. Any further check is passed as $extra (a command string).
case_run() {
  local title="$1" expect="$2" extra="$3" code=0 verdict=PASS
  shift 3
  "$@" > "$root/out" 2>&1 || code=$?
  if [ "$code" -ne "$expect" ]; then
    verdict=FAIL
  elif [ -n "$extra" ] && ! eval "$extra"; then
    verdict="FAIL (check: $extra)"
  fi
  [ "$verdict" = PASS ] || failures=$((failures + 1))
  echo
  echo "== $title: exit $code (expected $expect) $verdict"
  tail -n 4 "$root/out" | sed 's/^/   | /'
}

# shellcheck disable=SC2120 # passed through case_run, which shellcheck cannot follow
sign() { "$tools/sign-corpus.sh" sign stub/corpus "$@"; }
verify() { "$tools/sign-corpus.sh" verify stub/corpus; }

# --- the grammar, read the same way as Shard::parse_file_name ---
# In a subshell: sourcing defines sign-corpus.sh's own sign and verify.
grammar() (
  # shellcheck source=tools/sign-corpus.sh
  . "$tools/sign-corpus.sh"
  local line kind name read=0 wrong=0
  while IFS= read -r line; do
    case "$line" in '#'* | '') continue ;; esac
    kind="${line:0:2}"
    name="${line:3}"
    read=$((read + 1))
    if is_shard_name "$name"; then got=ok; else got=no; fi
    [ "$got" = "$kind" ] || { printf 'expected %s, got %s: %q\n' "$kind" "$got" "$name"; wrong=1; }
  done < "$here/shard-names.txt"
  echo "read $read names from shard-names.txt"
  return "$wrong"
)
case_run "grammar matches tools/testdata/shard-names.txt" 0 "" grammar

# --- the key verify checks with by default is the app's ---
# The list and signature tsuburu-update's tests carry were signed with the
# real key; they must verify with the key read from signed.rs.
app_key() (
  # shellcheck source=tools/sign-corpus.sh
  . "$tools/sign-corpus.sh"
  local source="$tools/../crates/tsuburu-update/src/signed.rs" hex
  write_app_key "$root/app.pub"
  printf 'aaaa  tsuburu-x86_64-unknown-linux-gnu.tar.gz\n' > "$root/listing"
  hex="$(awk '/const REAL_SIGNATURE: \[u8; 64\] = \[/ { on = 1; next } on && /\];/ { exit } on' "$source" \
    | grep -o '0x[0-9a-f][0-9a-f]' | sed 's/^0x//' | tr -d '\n')"
  [ "${#hex}" -eq 128 ] || { echo "could not read REAL_SIGNATURE"; return 1; }
  # shellcheck disable=SC2059 # the format is the bytes, as \x escapes
  printf "$(printf '%s' "$hex" | sed 's/../\\x&/g')" > "$root/listing.sig"
  openssl pkeyutl -verify -pubin -inkey "$root/app.pub" -rawin -in "$root/listing" -sigfile "$root/listing.sig"
)
case_run "the key read from signed.rs verifies what the publisher signed" 0 "" app_key

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "verify with the app's key refuses a list signed with another key" 1 \
  'grep -q "does not carry the publisher" "$root/out"' \
  env -u TSUBURU_TEST_PUBLISHER_PEM "$tools/sign-corpus.sh" verify stub/corpus

# --- sign-corpus.sh sign ---
release "$A" "$B"
case_run "no signed list, without --first-signing: stops" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "holds no signed list" "$root/out" && grep -q "never signed, run again with --first-signing" "$root/out" && grep -q "checkout that carries" "$root/out"' \
  sign
case_run "no signed list, with --first-signing (trust on first use): signs and writes the anchor" 0 \
  '[ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B")" ] && release_list_verifies && ! grep -q / "$STUB/assets/SHA256SUMS" && [ "$(uploads)" -eq 1 ] && grep -q "first signing" "$root/out" && grep -q "TSUBURU_TEST_PUBLISHER_PEM is set" "$root/out" && anchor_is_release_list && prints_commit_steps' \
  sign --first-signing
case_run "verify after signing, anchor equal to the release list: passes" 0 \
  'grep -q "is the one recorded in tools/corpus" "$root/out"' verify

: > "$STUB/calls.log"
case_run "--first-signing with an anchor: stops before anything is fetched" 1 \
  '[ ! -s "$STUB/calls.log" ] && grep -q "tools/corpus already records a signed list" "$root/out"' \
  sign --first-signing

age_anchor
: > "$STUB/calls.log"
case_run "anchor and release list match, shards unchanged: no upload, anchor untouched" 0 \
  '[ "$(uploads)" -eq 0 ] && grep -q "nothing to upload" "$root/out" && anchor_untouched && ! prints_commit_steps' sign

cp "$root/fixtures/$C" "$STUB/assets/$C"
# A new name is printed and must be counted with --new-count, so a shard
# nobody meant to add is not signed unseen.
: > "$STUB/calls.log"
case_run "new shard added, with an anchor, without --new-count: stops, names it, anchor untouched" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "^new: $C" "$root/out" && grep -q "run again with --new-count 1" "$root/out" && grep -q "Nothing was signed" "$root/out" && anchor_untouched' \
  sign
: > "$STUB/calls.log"
case_run "new shard added, with an anchor, --new-count too high: stops, nothing unexpected, anchor untouched" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "^new: $C" "$root/out" && grep -q "^--new-count 2, but the release holds only 1 " "$root/out" && grep -q "nothing unexpected is there" "$root/out" && anchor_untouched' \
  sign --new-count 2
: > "$STUB/calls.log"
case_run "new shard added, with an anchor, --new-count too low: stops, anchor untouched" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "^new: $C" "$root/out" && grep -q "^--new-count 0, but the release holds 1 " "$root/out" && grep -q "find out which one you did not expect" "$root/out" && anchor_untouched' \
  sign --new-count 0
: > "$STUB/calls.log"
case_run "--new-count that is not a number: stops before anything is fetched" 1 \
  'no_gh_calls && grep -q "^--new-count takes the number of new shard names" "$root/out"' \
  sign --new-count one
: > "$STUB/calls.log"
case_run "--new-count given twice: usage, nothing fetched" 1 \
  'no_gh_calls && grep -q "^usage:" "$root/out"' \
  sign --new-count 1 --new-count 1
: > "$STUB/calls.log"
case_run "--new-count outside sign: usage, nothing fetched" 1 \
  'no_gh_calls && grep -q "^usage:" "$root/out"' \
  "$tools/sign-corpus.sh" verify stub/corpus --new-count 1
: > "$STUB/calls.log"
case_run "new shard added, with an anchor: signs and updates the anchor" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "^new: $C" "$root/out" && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B" "$C")" ] && anchor_is_release_list && prints_commit_steps' \
  sign --new-count 1

# The upload goes through and the check after it fails: the anchor already
# records the uploaded pair, so the next signing has nothing to upload.
release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
anchor_release_list
cp "$root/fixtures/$C" "$STUB/assets/$C"
echo 2 > "$STUB/fail-pages-from"
case_run "upload succeeds, the check after it fails: the anchor records the uploaded list" 1 \
  '[ "$(uploads)" -eq 1 ] && grep -q "the listing broke off" "$root/out" && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B" "$C")" ] && anchor_is_release_list && prints_commit_steps' \
  sign --new-count 1
rm "$STUB/fail-pages-from"
age_anchor
: > "$STUB/calls.log"
case_run "signing again after that: nothing to upload, anchor untouched" 0 \
  '[ "$(uploads)" -eq 0 ] && grep -q "nothing to upload" "$root/out" && anchor_untouched && anchor_is_release_list' sign
# Repeating the same command keeps --new-count 1, but the anchor now holds C.
: > "$STUB/calls.log"
case_run "the same --new-count again after that: stops, says to sign again without --new-count" 1 \
  '[ "$(uploads)" -eq 0 ] && ! grep -q "^new: " "$root/out" && grep -q "^--new-count 1, but the release holds only 0 " "$root/out" && grep -q "sign again without --new-count" "$root/out" && anchor_untouched && anchor_is_release_list' \
  sign --new-count 1

# The upload itself fails: nothing reaches the release, or only the first
# file, or both do and gh still exits 1. The anchor is written only after an
# upload that returned, so it never records a pair the release may not hold.
for fail in none first; do
  release "$A" "$B"
  echo "$fail" > "$STUB/fail-upload"
  case_run "first signing, upload fails ($fail uploaded): stops, no anchor" 1 \
    '[ "$(uploads)" -eq 1 ] && grep -q "stub gh: the upload failed" "$root/out" && no_anchor && ! grep -q "wrote the signed list" "$root/out"' \
    sign --first-signing
  rm "$STUB/fail-upload"
  case_run "first signing again after that ($fail uploaded): signs and writes the anchor" 0 \
    '[ "$(uploads)" -eq 2 ] && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B")" ] && release_list_verifies && anchor_is_release_list && prints_commit_steps' \
    sign --first-signing
done
# A later signing: the release and the anchor hold the list of A and B, and C
# was added.
added_shard() {
  release "$A" "$B"
  put_signed_list "$(expected_list "$A" "$B")
"
  anchor_release_list
  cp "$root/fixtures/$C" "$STUB/assets/$C"
  age_anchor
}
for fail in none first; do
  added_shard
  echo "$fail" > "$STUB/fail-upload"
  case_run "later signing, upload fails ($fail uploaded): stops, anchor untouched" 1 \
    '[ "$(uploads)" -eq 1 ] && grep -q "stub gh: the upload failed" "$root/out" && anchor_untouched && [ "$(cat "$anchor/SHA256SUMS")" = "$(expected_list "$A" "$B")" ] && ! grep -q "wrote the signed list" "$root/out"' \
    sign --new-count 1
  rm "$STUB/fail-upload"
  case_run "later signing again after that ($fail uploaded): signs and updates the anchor" 0 \
    '[ "$(uploads)" -eq 2 ] && grep -q "^new: $C" "$root/out" && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B" "$C")" ] && release_list_verifies && anchor_is_release_list && prints_commit_steps' \
    sign --new-count 1
done
added_shard
echo after > "$STUB/fail-upload"
case_run "upload lands but gh exits 1: stops, anchor untouched" 1 \
  '[ "$(uploads)" -eq 1 ] && grep -q "stub gh: the upload failed" "$root/out" && anchor_untouched && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B" "$C")" ] && release_list_verifies' \
  sign --new-count 1
rm "$STUB/fail-upload"
: > "$STUB/calls.log"
case_run "signing again after that: stops at disagree with the adoption steps" 1 \
  '! shards_fetched && [ "$(uploads)" -eq 0 ] && anchor_untouched && grep -q "disagree" "$root/out" && grep -q -- "-D $root/repo/tools/corpus --clobber" "$root/out" && grep -q "sign-corpus.sh verify stub/corpus" "$root/out" && prints_commit_steps' \
  sign

# The release carries a list that verifies, but the checkout records none.
release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "the release has a verifying list but there is no anchor: stops" 1 \
  '! shards_fetched && [ "$(uploads)" -eq 0 ] && grep -q "but tools/corpus records none" "$root/out" && grep -q -- "-D $root/repo/tools/corpus" "$root/out" && grep -q "sign-corpus.sh verify stub/corpus" "$root/out" && no_anchor' sign
case_run "the release has a verifying list but there is no anchor, with --first-signing: stops" 1 \
  '! shards_fetched && [ "$(uploads)" -eq 0 ] && grep -q "but tools/corpus records none" "$root/out" && no_anchor' \
  sign --first-signing

# A previous signed list holding another digest for B under the same name
# (same 16 leading digits), as a shard replaced on the release would show.
changed_previous() {
  release "$A" "$B"
  local digest changed
  digest="$(sha256_of "$root/fixtures/$B")"
  changed="${digest:0:63}$([ "${digest:63:1}" = 0 ] && echo 1 || echo 0)"
  put_signed_list "$(expected_list "$A" "$B" | sed "s/^$digest/$changed/")
"
  anchor_release_list
}
changed_previous
age_anchor
case_run "changed hash with an anchor, without --replace: stops" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "was signed as" "$root/out" && anchor_untouched' sign
changed_previous
case_run "changed hash with an anchor, with --replace: signs and updates the anchor" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "replaced on purpose: $B" "$root/out" && release_list_verifies && anchor_is_release_list && prints_commit_steps' \
  sign --replace "$B"

# An upload with --replace goes through and the check after it fails: the
# anchor already records the replacement, so --replace has nothing left to
# name, and signing again without it finds nothing to upload.
changed_previous
echo 2 > "$STUB/fail-pages-from"
case_run "upload with --replace succeeds, the check after it fails: the anchor records the uploaded list" 1 \
  '[ "$(uploads)" -eq 1 ] && grep -q "the listing broke off" "$root/out" && anchor_is_release_list && release_list_verifies' \
  sign --replace "$B"
rm "$STUB/fail-pages-from"
case_run "the same --replace again after that: stops, says to sign again without --replace" 1 \
  '[ "$(uploads)" -eq 1 ] && grep -q "if an earlier run already uploaded this change, sign again without --replace" "$root/out" && anchor_is_release_list' \
  sign --replace "$B"
case_run "signing again without --replace: nothing to upload" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "nothing to upload" "$root/out" && anchor_is_release_list' sign

# A previous signed list naming C, which the release no longer holds.
removed_previous() {
  release "$A" "$B"
  put_signed_list "$(expected_list "$A" "$B" "$C")
"
  anchor_release_list
}
removed_previous
case_run "removed name without --replace: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "is gone from the release" "$root/out"' sign
removed_previous
case_run "removed name with --replace: signs" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "withdrawn on purpose: $C" "$root/out" && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B")" ] && anchor_is_release_list' \
  sign --replace "$C"

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
anchor_release_list
case_run "--replace naming an unchanged shard: stops" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "^--replace $A: the signed list does not hold" "$root/out"' sign --replace "$A"

release "$A" "$B" "$C"
put_signed_list "$(expected_list "$A" "$B")
"
anchor_release_list
case_run "--replace naming a shard the previous list never held: stops" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "^--replace $C: the signed list does not hold" "$root/out"' \
  sign --replace "$C"

# Shard names carry the content hash, so a re-sharded file is a withdrawn name
# and a new one: both flags in one run.
release "$A" "$B" "$C"
put_signed_list "$(expected_list "$A" "$B" "$D")
"
anchor_release_list
case_run "--replace of a withdrawn name with --new-count 1 for its successor: signs" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "withdrawn on purpose: $D" "$root/out" && grep -q "^new: $C" "$root/out" && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B" "$C")" ] && release_list_verifies && anchor_is_release_list' \
  sign --replace "$D" --new-count 1

# The release lost its list; the anchor still records it.
lost_release_list() {
  release "$A" "$B"
  put_signed_list "$(expected_list "$A" "$B")
"
  anchor_release_list
  rm "$STUB/assets/SHA256SUMS" "$STUB/assets/SHA256SUMS.sig"
}
lost_release_list
age_anchor
case_run "release list deleted, anchor present, shards unchanged: signs again against the anchor" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "must match the one recorded in tools/corpus" "$root/out" && ! grep -q "first signing" "$root/out" && release_list_verifies && anchor_is_release_list && anchor_untouched && ! prints_commit_steps' \
  sign

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
anchor_release_list
printf 'changed\n' >> "$STUB/assets/SHA256SUMS"
case_run "release pair does not verify, anchor present, shards unchanged: signs again against the anchor" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "that do not verify; the new list must match the one recorded in tools/corpus" "$root/out" && release_list_verifies && anchor_is_release_list' \
  sign

changed_previous
rm "$STUB/assets/SHA256SUMS" "$STUB/assets/SHA256SUMS.sig"
case_run "release list deleted, anchor present, changed hash without --replace: stops" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "was signed as" "$root/out"' sign
changed_previous
rm "$STUB/assets/SHA256SUMS" "$STUB/assets/SHA256SUMS.sig"
case_run "release list deleted, anchor present, changed hash with --replace: signs and updates the anchor" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "replaced on purpose: $B" "$root/out" && ! grep -q "first signing" "$root/out" && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B")" ] && release_list_verifies && anchor_is_release_list && prints_commit_steps' \
  sign --replace "$B"

lost_release_list
cp "$anchor/SHA256SUMS" "$STUB/assets/SHA256SUMS"
case_run "only SHA256SUMS on the release, anchor present, shards unchanged: signs again against the anchor" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "holds SHA256SUMS without SHA256SUMS.sig; the new list must match the one recorded in tools/corpus" "$root/out" && release_list_verifies && anchor_is_release_list' \
  sign

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
put_signed_anchor "$(expected_list "$A" "$B" "$C")
"
case_run "release list differs from the anchor: stops before any shard is fetched" 1 \
  '! shards_fetched && [ "$(uploads)" -eq 0 ] && grep -q "release list and the repository anchor in tools/corpus disagree" "$root/out" && grep -q -- "-D $root/repo/tools/corpus --clobber" "$root/out" && grep -q "sign-corpus.sh verify stub/corpus" "$root/out"' sign

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
anchor_release_list
printf 'changed\n' >> "$anchor/SHA256SUMS"
: > "$STUB/calls.log"
case_run "anchor that does not verify: stops before anything is fetched" 1 \
  '[ ! -s "$STUB/calls.log" ] && grep -q "anchor in tools/corpus does not verify" "$root/out" && grep -q "openssl: " "$root/out" && takes_release_pair' sign

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
anchor_release_list
rm "$anchor/SHA256SUMS.sig"
: > "$STUB/calls.log"
case_run "anchor with the list but no signature: stops before anything is fetched" 1 \
  '[ ! -s "$STUB/calls.log" ] && grep -q "tools/corpus holds only one of" "$root/out" && takes_release_pair && ! grep -q "say how" "$root/out"' sign

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
put_signed_anchor "$(expected_list "$A" "$B")
not a line of a list
"
case_run "anchor that verifies but is not a valid list: stops before anything is fetched" 1 \
  'no_gh_calls && grep -q "anchor in tools/corpus is not a valid list of shards" "$root/out" && takes_release_pair' sign

# The anchor must be the plain files in the checkout, not links to elsewhere.
release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
anchor_release_list "$root/elsewhere"
ln -s "$root/elsewhere/tools/corpus" "$anchor"
case_run "tools/corpus is a symbolic link: stops before anything is fetched" 1 \
  'no_gh_calls && grep -q "symbolic link" "$root/out"' sign
rm "$anchor"
mkdir "$anchor"
ln -s "$root/nowhere" "$anchor/SHA256SUMS"
ln -s "$root/nowhere.sig" "$anchor/SHA256SUMS.sig"
case_run "the anchor files are dangling symbolic links: verify stops before anything is fetched" 1 \
  'no_gh_calls && grep -q "symbolic link" "$root/out"' verify
rm -rf "$root/elsewhere"

# tools/corpus cannot be written: the upload went through, so the run stops
# and says how to take the release's pair instead.
release "$A" "$B"
mkdir "$anchor"
chmod 555 "$anchor"
if [ "$(id -u)" -eq 0 ]; then
  echo
  echo "== tools/corpus cannot be written: skipped, file modes do not hold for root"
else
  case_run "tools/corpus cannot be written: stops, says how to take the release's pair" 1 \
    '[ "$(uploads)" -eq 1 ] && grep -q "writing it to $root/repo/tools/corpus failed" "$root/out" && grep -q -- "--clobber" "$root/out" && ! grep -q "wrote the signed list" "$root/out" && no_anchor' \
    sign --first-signing
fi
chmod 755 "$anchor"

release "$A" "$B"
printf 'not a shard\n' > "$STUB/assets/tsuburu-9.9.9.apk"
case_run "non-.tsd asset: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "which is not a shard" "$root/out"' sign --first-signing

release "$A" "$B"
printf '%s\n' "$A" > "$STUB/duplicate"
case_run "duplicate name: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "twice" "$root/out"' sign --first-signing

release "$A" "$B"
printf 'sha256:%s\n' "$(printf 'x' | { sha256sum 2> /dev/null || shasum -a 256; } | cut -d' ' -f1)" > "$STUB/digests/$A"
case_run "digest differs from what GitHub reports: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "GitHub reports" "$root/out"' sign --first-signing

release "$A" "$B"
printf 'broken in transit\n' > "$STUB/corrupt/$B"
case_run "broken download: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "GitHub reports" "$root/out" && no_anchor' sign --first-signing

release "$A" "$B"
: > "$STUB/skip/$B"
case_run "fewer shards downloaded than listed: stops" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "downloaded a different number of shards" "$root/out"' \
  sign --first-signing

release "$A" "$B"
echo 1 > "$STUB/cap"
case_run "the release names fewer assets than its pages list: sign stops" 1 \
  '[ "$(uploads)" -eq 0 ] && ! grep -q "^gh release download" "$STUB/calls.log" && grep -q "names 1 assets, but listing them page by page gives 2" "$root/out"' \
  sign --first-signing

release "$A" "$B"
: > "$STUB/fail-pages"
case_run "gh fails part-way through the page listing: sign stops" 1 \
  'nothing_fetched_or_uploaded && grep -q "the listing broke off" "$root/out"' \
  sign --first-signing

release "$A" "$B"
: > "$STUB/hide/$B"
case_run "the page listing leaves out an asset the release names: sign stops" 1 \
  'nothing_fetched_or_uploaded && grep -q "names 2 assets, but listing them page by page gives 1" "$root/out"' \
  sign --first-signing

release "$A" "$B"
echo none > "$STUB/digests/$A"
case_run "asset with no digest: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "no digest" "$root/out"' sign --first-signing

release "$A" "$B"
echo starter > "$STUB/states/$B"
case_run "asset not fully uploaded: stops" 1 '[ "$(uploads)" -eq 0 ]' sign --first-signing

release "$A" "$B"
printf 'nonsense\n' > "$STUB/assets/SHA256SUMS"
case_run "only SHA256SUMS, no signature: stops" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "holds SHA256SUMS without SHA256SUMS.sig" "$root/out"' \
  sign
release "$A" "$B"
printf 'nonsense' > "$STUB/assets/SHA256SUMS.sig"
case_run "only SHA256SUMS.sig, no list: stops" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "holds SHA256SUMS.sig without SHA256SUMS" "$root/out"' \
  sign

# A pair that does not verify: the list signed, then changed.
unverified_pair() {
  release "$A" "$B"
  put_signed_list "$(expected_list "$A" "$B")
"
  printf 'changed\n' >> "$STUB/assets/SHA256SUMS"
}
unverified_pair
case_run "a pair that does not verify, without --first-signing: stops and shows openssl" 1 \
  '[ "$(uploads)" -eq 0 ] && grep -q "that do not verify" "$root/out" && grep -q "openssl: " "$root/out"' \
  sign
unverified_pair
case_run "a pair that does not verify, no anchor, with --first-signing: signs and writes the anchor" 0 \
  '[ "$(uploads)" -eq 1 ] && release_list_verifies && grep -q "first signing: the release holds a SHA256SUMS and SHA256SUMS.sig that do not verify" "$root/out" && anchor_is_release_list' \
  sign --first-signing

release "$A" "$B"
case_run "--first-signing with --replace: stops before anything is fetched" 1 \
  '[ ! -s "$STUB/calls.log" ] && grep -q "use one or the other" "$root/out"' \
  sign --first-signing --replace "$A"
case_run "--first-signing with --new-count: stops before anything is fetched" 1 \
  '[ ! -s "$STUB/calls.log" ] && grep -q "^--new-count compares with a signed list" "$root/out"' \
  sign --first-signing --new-count 1

# releases.pub is not the key the app (here: the test key) checks with.
openssl genpkey -algorithm ed25519 -out "$root/other.key" 2> /dev/null
openssl pkey -in "$root/other.key" -pubout -out "$root/other.pub"
release "$A" "$B"
case_run "releases.pub is not the app's key: stops before anything is fetched" 1 \
  '[ ! -s "$STUB/calls.log" ] && grep -q "releases.pub is not the key copies of tsuburu check with" "$root/out"' \
  env TSUBURU_TEST_PUBLISHER_PEM="$root/other.pub" "$tools/sign-corpus.sh" sign stub/corpus --first-signing

# --- sign-corpus.sh check-anchor, which CI runs ---
check_anchor() { "$tools/sign-corpus.sh" check-anchor; }
release "$A" "$B"
case_run "check-anchor without an anchor: passes with a notice, no gh call" 0 \
  'no_gh_calls && grep -q "no signed list is recorded in tools/corpus yet" "$root/out"' check_anchor
case_run "check-anchor --require without an anchor: fails, no gh call" 1 \
  'no_gh_calls && grep -q "no signed list is recorded in tools/corpus of $root/repo, and --require needs one" "$root/out"' \
  "$tools/sign-corpus.sh" check-anchor --require
put_signed_anchor "$(expected_list "$A" "$B")
"
case_run "check-anchor with a valid anchor: passes, no gh call" 0 \
  'no_gh_calls && grep -q "records a signed list of 2 shards" "$root/out"' check_anchor
case_run "check-anchor --require with a valid anchor: passes, no gh call" 0 \
  'no_gh_calls && grep -q "records a signed list of 2 shards" "$root/out"' \
  "$tools/sign-corpus.sh" check-anchor --require
printf 'changed\n' >> "$anchor/SHA256SUMS"
case_run "check-anchor with an anchor that does not verify: fails, no gh call" 1 \
  'no_gh_calls && grep -q "anchor in tools/corpus does not verify" "$root/out" && ! grep -q -- "--clobber" "$root/out"' check_anchor
case_run "check-anchor with an argument: usage" 1 'no_gh_calls && grep -q "usage:" "$root/out"' \
  "$tools/sign-corpus.sh" check-anchor stub/corpus
case_run "--require with verify: usage" 1 'no_gh_calls && grep -q "usage:" "$root/out"' \
  "$tools/sign-corpus.sh" verify stub/corpus --require

# --- sign-corpus.sh verify ---
release "$A" "$B"
case_run "verify without a list: fails" 1 'grep -q "has no signed list" "$root/out"' verify

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "verify a valid signed list, no anchor: passes with a notice" 0 \
  'grep -q "valid signed list of 2 shards" "$root/out" && grep -q "no signed list is recorded in tools/corpus" "$root/out"' verify
anchor_release_list
case_run "verify with the anchor equal to the release list: passes" 0 \
  'grep -q "valid signed list of 2 shards" "$root/out" && grep -q "is the one recorded in tools/corpus" "$root/out" && ! grep -q "no signed list is recorded" "$root/out"' verify

echo 3 > "$STUB/cap"
case_run "verify when the release names fewer assets than its pages list: fails" 1 \
  'grep -q "names 3 assets, but listing them page by page gives 4" "$root/out"' verify
rm "$STUB/cap"

: > "$STUB/fail-pages"
: > "$STUB/calls.log"
case_run "verify when gh fails part-way through the page listing: fails" 1 \
  'nothing_fetched_or_uploaded && grep -q "the listing broke off" "$root/out"' verify
rm "$STUB/fail-pages"

: > "$STUB/hide/$B"
: > "$STUB/calls.log"
case_run "verify when the page listing leaves out an asset the release names: fails" 1 \
  'nothing_fetched_or_uploaded && grep -q "names 4 assets, but listing them page by page gives 3" "$root/out"' verify
rm "$STUB/hide/$B"

printf 'changed\n' >> "$STUB/assets/SHA256SUMS"
case_run "verify a list changed after signing: fails" 1 'grep -q "signature" "$root/out" && grep -q "openssl: " "$root/out"' verify

release "$A"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "verify a list naming a shard the release lacks: fails" 1 'grep -q "$B is listed" "$root/out"' verify

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
put_signed_anchor "$(expected_list "$A" "$B" "$C")
"
case_run "verify with an anchor that differs from the release list: fails" 1 \
  'grep -q "release list and the repository anchor in tools/corpus disagree" "$root/out"' verify

anchor_release_list
printf 'changed\n' >> "$anchor/SHA256SUMS"
: > "$STUB/calls.log"
case_run "verify with an anchor that does not verify: fails before anything is fetched" 1 \
  '[ ! -s "$STUB/calls.log" ] && grep -q "anchor in tools/corpus does not verify" "$root/out"' verify

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
$(sha256_of "$root/fixtures/$A")  tsuburu-9.9.9.apk
"
case_run "verify a signed list with a line that is not a shard: fails" 1 'grep -q "not a valid list" "$root/out"' verify

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "the test key inside the publish gate: refused" 1 \
  '[ ! -s "$STUB/calls.log" ] && grep -q "refused while publish-release.sh checks the corpus" "$root/out"' \
  env TSUBURU_CORPUS_GATE=1 "$tools/sign-corpus.sh" verify stub/corpus

# --- tools/publish-release.sh stops unless the corpus is signed ---
# It refuses the test key, so it runs from a copy of the checkout whose
# signed.rs carries the throwaway key as PUBLISHER, with the test key unset.
# The gate needs the anchor committed, so that copy is a git repository.
checkout="$root/checkout"
copy_checkout "$checkout"
{
  echo 'pub(crate) const PUBLISHER: [u8; 32] = ['
  openssl pkey -pubin -in "$TSUBURU_SIGNING_DIR/releases.pub" -outform DER | tail -c 32 | od -An -tx1 \
    | tr -s ' \n' '\n\n' | sed -n 's/^\([0-9a-f][0-9a-f]\)$/    0x\1,/p'
  echo '];'
} > "$checkout/crates/tsuburu-update/src/signed.rs"
git -C "$checkout" -c init.defaultBranch=main init -q
git -C "$checkout" add -A
git -C "$checkout" commit -q -m "chore: the checkout"
commit_checkout_anchor() {
  git -C "$checkout" add tools/corpus/SHA256SUMS tools/corpus/SHA256SUMS.sig
  git -C "$checkout" commit -q -m "chore(corpus): record the signed corpus list" -- tools/corpus/SHA256SUMS tools/corpus/SHA256SUMS.sig
}
# It sources the Android SDK next, which this machine does not have: getting
# that far is what "continues" means here.
publish() {
  (cd "$root" && env -u TSUBURU_TEST_PUBLISHER_PEM ANDROID_HOME="$root/no-sdk" "$checkout/tools/publish-release.sh" v9.9.9 stub/corpus)
}
checkout_sign_corpus() {
  env -u TSUBURU_TEST_PUBLISHER_PEM "$checkout/tools/sign-corpus.sh" "$@"
}
gate_stopped() {
  grep -q "the corpus check did not pass; see the lines above" "$root/out" && ! grep -q "no Android SDK" "$root/out"
}
release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "publish-release.sh with the corpus signed but no anchor: stops, no gh call" 1 \
  'no_gh_calls && grep -q "no signed list is recorded in tools/corpus" "$root/out" && grep -q -- "-D $checkout/tools/corpus" "$root/out" && gate_stopped' publish
anchor_release_list "$checkout"
case_run "publish-release.sh with an anchor that is not committed: stops, no gh call" 1 \
  'no_gh_calls && grep -q "not committed" "$root/out" && gate_stopped' publish
commit_checkout_anchor
case_run "publish-release.sh with the corpus signed and the anchor committed: continues" 1 \
  'grep -q "valid signed list" "$root/out" && grep -q "is the one recorded in tools/corpus" "$root/out" && grep -q "no Android SDK" "$root/out" && ! grep -q TSUBURU_TEST_PUBLISHER_PEM "$root/out"' publish
release "$A" "$B"
case_run "publish-release.sh with the corpus not signed: stops" 1 \
  'grep -q "has no signed list" "$root/out" && gate_stopped' publish
publish_with_test_key() {
  (cd "$root" && ANDROID_HOME="$root/no-sdk" "$checkout/tools/publish-release.sh" v9.9.9 stub/corpus)
}
release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "publish-release.sh with the test key set: stops" 1 \
  'grep -q "refused while publish-release.sh checks the corpus" "$root/out" && gate_stopped' \
  publish_with_test_key
put_signed_anchor "$(expected_list "$A" "$B" "$C")
" "$checkout"
case_run "publish-release.sh with a changed anchor that is not committed: stops, no gh call" 1 \
  'no_gh_calls && grep -q "not committed" "$root/out" && gate_stopped' publish
commit_checkout_anchor
case_run "publish-release.sh with a committed anchor that differs from the release list: stops" 1 \
  'grep -q "release list and the repository anchor in tools/corpus disagree" "$root/out" && gate_stopped' publish

# The same checkout, anchor and all, but not a git repository.
plain="$root/plain"
copy_checkout "$plain"
cp "$checkout/crates/tsuburu-update/src/signed.rs" "$plain/crates/tsuburu-update/src/signed.rs"
release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
anchor_release_list "$plain"
publish_from_plain() {
  (cd "$root" && env -u TSUBURU_TEST_PUBLISHER_PEM ANDROID_HOME="$root/no-sdk" "$plain/tools/publish-release.sh" v9.9.9 stub/corpus)
}
case_run "publish-release.sh outside a git checkout: stops first, no gh call" 1 \
  'no_gh_calls && grep -qF "$plain is not the top of a git checkout; run publish-release.sh from a git checkout that carries the tag" "$root/out" && ! grep -q "not committed" "$root/out" && gate_stopped' \
  publish_from_plain
rm -rf "$plain/tools/corpus"
case_run "publish-release.sh outside a git checkout, no anchor: stops first, no gh call" 1 \
  'no_gh_calls && grep -qF "$plain is not the top of a git checkout" "$root/out" && ! grep -q -- "--first-signing" "$root/out" && gate_stopped' \
  publish_from_plain
printf 'gitdir: %s\n' "$root/no-such-git" > "$plain/.git"
case_run "publish-release.sh where git refuses the checkout: shows git's message, no gh call" 1 \
  'no_gh_calls && grep -q "^fatal: " "$root/out" && grep -qF "$plain is not the top of a git checkout" "$root/out" && gate_stopped' \
  publish_from_plain
rm -rf "$plain"

# --- an anchor in git history that the working tree lacks ---
rm -rf "$checkout/tools/corpus"
: > "$STUB/calls.log"
case_run "anchor in git history, none in the working tree: sign stops, no gh call" 1 \
  'no_gh_calls && grep -q "git history of $checkout records a signed list in tools/corpus" "$root/out" && grep -q "checkout that carries" "$root/out"' \
  checkout_sign_corpus sign stub/corpus --first-signing
case_run "anchor in git history, none in the working tree: verify stops, no gh call" 1 \
  'no_gh_calls && grep -q "git history of $checkout records a signed list in tools/corpus" "$root/out"' \
  checkout_sign_corpus verify stub/corpus
git -C "$checkout" checkout -q -- tools/corpus
case_run "anchor restored from git: check-anchor passes" 0 \
  'no_gh_calls && grep -q "records a signed list of 3 shards" "$root/out"' checkout_sign_corpus check-anchor
rm -rf "$checkout"

# An anchor that was never committed, only put aside with `git stash -u`: the
# stash keeps untracked files in a side parent, which the history check must
# walk too.
stashed="$root/stashed"
copy_checkout "$stashed"
git -C "$stashed" -c init.defaultBranch=main init -q
git -C "$stashed" add -A
git -C "$stashed" commit -q -m "chore: the checkout"
put_signed_anchor "$(expected_list "$A" "$B")
" "$stashed"
git -C "$stashed" stash push -q -u -m dry-run
: > "$STUB/calls.log"
case_run "anchor only in a git stash, none in the working tree: check-anchor stops" 1 \
  '[ ! -e "$stashed/tools/corpus/SHA256SUMS" ] && no_gh_calls && grep -q "git history of $stashed records a signed list in tools/corpus" "$root/out"' \
  "$stashed/tools/sign-corpus.sh" check-anchor
# A later stash pushes it down to the reflog of refs/stash, which --all alone
# does not walk.
printf 'later\n' >> "$stashed/tools/testdata/shard-names.txt"
git -C "$stashed" stash push -q -m dry-run-later
case_run "anchor only in the older of two git stashes: check-anchor stops" 1 \
  '[ "$(git -C "$stashed" stash list | wc -l)" -eq 2 ] && no_gh_calls && grep -q "git history of $stashed records a signed list in tools/corpus" "$root/out"' \
  "$stashed/tools/sign-corpus.sh" check-anchor
rm -rf "$stashed"

# --- tools/publish-release.sh check_source, over local tags only ---
# The mirror's tree comes from a `gh` function standing in for the API; the
# filtered tree is built here with a plain `git rm`, apart from how the script
# builds it.
src="$root/source"
mkdir -p "$src/.claude" "$src/docs/context" "$src/docs/plans" "$src/docs/superpowers" "$src/docs/images" "$src/tools"
for file in CLAUDE.md .claude/settings.json docs/context/overview.md docs/plans/a.md \
  docs/superpowers/a.md docs/images/a.txt paseo.json tools/a.sh README.md; do
  echo "$file" > "$src/$file"
done
git -C "$src" -c init.defaultBranch=main init -q
git -C "$src" add -A
git -C "$src" commit -q -m "chore: before the list"
git -C "$src" tag -a -m v1.0.0 v1.0.0
mkdir -p "$src/.github"
printf '# the paths\n%s\n' CLAUDE.md .claude/ docs/context/ docs/plans/ docs/superpowers/ paseo.json > "$src/.github/mirror-hidden-paths"
git -C "$src" add -A
git -C "$src" commit -q -m "ci: the list"
git -C "$src" tag -a -m v1.1.0 v1.1.0
# $1 is the tag; any further arguments are dropped as well as the six paths.
filtered_tree() {
  git -C "$src" checkout -q --detach "$1"
  shift
  git -C "$src" rm -r -q --cached CLAUDE.md .claude docs/context docs/plans docs/superpowers paseo.json "$@"
  git -C "$src" write-tree
  git -C "$src" reset -q --hard
}
whole_v10="$(git -C "$src" rev-parse 'v1.0.0^{tree}')"
filtered_v10="$(filtered_tree v1.0.0)"
whole_v11="$(git -C "$src" rev-parse 'v1.1.0^{tree}')"
filtered_v11="$(filtered_tree v1.1.0)"
git -C "$src" checkout -q main
echo tools/ >> "$src/.github/mirror-hidden-paths"
git -C "$src" commit -q -am "ci: hide more"
git -C "$src" tag -a -m v1.2.0 v1.2.0
# The tree the first-round check accepted for that tag: every listed path gone, tools/ too.
filtered_v12_widened="$(filtered_tree v1.2.0 tools)"
git -C "$src" checkout -q main
sed 's/^CLAUDE\.md$/CLADE.md/' "$src/.github/mirror-hidden-paths" | grep -v '^tools/$' > "$src/list"
mv "$src/list" "$src/.github/mirror-hidden-paths"
git -C "$src" commit -q -am "ci: a typo"
git -C "$src" tag -a -m v1.3.0 v1.3.0
whole_v13="$(git -C "$src" rev-parse 'v1.3.0^{tree}')"
filtered_v13="$(filtered_tree v1.3.0)"
git -C "$src" checkout -q main
# $1 is the tag, then the list's lines after the comment.
tag_with_list() {
  local tag="$1"
  shift
  printf '# the paths\n' > "$src/.github/mirror-hidden-paths"
  printf '%s\n' "$@" >> "$src/.github/mirror-hidden-paths"
  git -C "$src" commit -q -am "ci: list for $tag"
  git -C "$src" tag -a -m "$tag" "$tag"
}
tag_with_list v1.4.0 $'CLAUDE.md\r' $'.claude/\r' $'docs/context/\r' $'docs/plans/\r' $'docs/superpowers/\r' $'paseo.json\r'
tag_with_list v1.5.0 CLAUDE.md .claude/ docs/context/ docs/plans/ docs/superpowers/ paseo.json CLAUDE.md
tag_with_list v1.6.0 CLAUDE.md .claude docs/context/ docs/plans/ docs/superpowers/ paseo.json
tag_with_list v1.7.0 CLAUDE.md .claude/ docs/context/ docs/plans/ docs/superpowers/ 'paseo.json '
# The list v0.6.21 carries: the five paths from before docs/superpowers/.
tag_with_list v1.8.0 CLAUDE.md .claude/ docs/context/ docs/plans/ paseo.json
# $1 is the tag, $2 the tree the mirror's commit holds.
check_source_of() (
  cd "$src"
  # shellcheck source=tools/publish-release.sh
  . "$tools/publish-release.sh"
  tag="$1"
  repo=stub/mirror
  work="$(mktemp -d "$root/publish-work.XXXXXX")"
  mirror_tree="$2"
  gh() { printf '%s\n' "$mirror_tree"; }
  check_source stub-commit
)
checkout_untouched() {
  [ -z "$(git -C "$src" status --porcelain)" ] && [ "$(git -C "$src" rev-parse HEAD)" = "$(git -C "$src" rev-parse main)" ]
}
case_run "check_source, tag with the list, mirror without the paths: accepted" 0 \
  'checkout_untouched' check_source_of v1.1.0 "$filtered_v11"
case_run "check_source, tag with the list, mirror with the paths: refused" 1 \
  'checkout_untouched && grep -q "the mirror published" "$root/out"' check_source_of v1.1.0 "$whole_v11"
case_run "check_source, tag with the list, other source: refused" 1 \
  'grep -q "the release was not built from this source" "$root/out"' check_source_of v1.1.0 "$filtered_v10"
case_run "check_source, tag with a widened list: refused, naming the line" 1 \
  'grep -q "listed there, not here: tools/" "$root/out" && ! grep -q "expected here" "$root/out"' \
  check_source_of v1.2.0 "$filtered_v12_widened"
case_run "check_source, tag with a misspelt list: refused, naming both lines" 1 \
  'grep -q "listed there, not here: CLADE.md" "$root/out" && grep -q "expected here, not listed there: CLAUDE.md" "$root/out"' \
  check_source_of v1.3.0 "$filtered_v13"
case_run "check_source, tag with a misspelt list, mirror whole: refused" 1 \
  'grep -q "listed there, not here: CLADE.md" "$root/out"' check_source_of v1.3.0 "$whole_v13"
case_run "check_source, tag with a CRLF list: refused" 1 \
  'grep -qF "listed there, not here: \$'"'"'CLAUDE.md\\r'"'"'" "$root/out" && grep -q "expected here, not listed there: CLAUDE.md" "$root/out"' \
  check_source_of v1.4.0 "$filtered_v11"
case_run "check_source, tag with a duplicated line: refused as a duplicate" 1 \
  'grep -q "listed more than once: CLAUDE.md" "$root/out" && ! grep -q "listed there, not here" "$root/out" && ! grep -q "expected here" "$root/out"' \
  check_source_of v1.5.0 "$filtered_v11"
case_run "check_source, tag listing .claude without the slash: refused" 1 \
  'grep -q "listed there, not here: .claude$" "$root/out" && grep -q "expected here, not listed there: .claude/" "$root/out"' \
  check_source_of v1.6.0 "$filtered_v11"
case_run "check_source, tag listing paseo.json with a trailing space: refused" 1 \
  'grep -qF "listed there, not here: paseo.json\\ " "$root/out" && grep -q "expected here, not listed there: paseo.json" "$root/out"' \
  check_source_of v1.7.0 "$filtered_v11"
case_run "check_source, tag with the previous five-line list: refused, naming the missing line" 1 \
  'grep -q "expected here, not listed there: docs/superpowers/" "$root/out" && ! grep -q "listed there, not here" "$root/out"' \
  check_source_of v1.8.0 "$filtered_v11"
case_run "check_source, tag without the list, mirror whole: accepted" 0 \
  'checkout_untouched' check_source_of v1.0.0 "$whole_v10"
case_run "check_source, tag without the list, mirror without the paths: refused" 1 \
  'grep -q "the release was not built from this source" "$root/out"' check_source_of v1.0.0 "$filtered_v10"
# git rm skips paths outside the sparse cone, so the scratch index would keep
# them and the whole tree would pass for the filtered one.
git -C "$src" sparse-checkout set tools
case_run "check_source, sparse checkout: refused" 1 \
  'grep -q "is this checkout sparse" "$root/out"' check_source_of v1.1.0 "$filtered_v11"
git -C "$src" sparse-checkout disable
rm -rf "$src"

real_corpus_after="$(real_corpus_state)"
echo
if [ "$real_corpus_after" = "$real_corpus_before" ]; then
  echo "== the checkout's own tools/corpus: unchanged PASS"
else
  echo "== the checkout's own tools/corpus: changed FAIL"
  failures=$((failures + 1))
fi
echo
if [ "$failures" -eq 0 ]; then
  echo "all cases ended as expected"
else
  echo "$failures case(s) did not end as expected"
  exit 1
fi
