#!/usr/bin/env bash
# Dry runs of tools/sign-corpus.sh and of the corpus check in
# tools/publish-release.sh, against a stub `gh` that keeps a fake `corpus`
# release in a temporary folder, with a throwaway key. Nothing reaches the
# network or a real key: HOME is a temporary folder, GH_TOKEN is empty,
# GH_HOST names no host, and the stub is checked to be the `gh` on PATH.
#
#   tools/testdata/dry-run-sign-corpus.sh
#
# Needs bash, jq, openssl with Ed25519, and sha256sum or shasum. Prints each
# case with its exit code and last lines, and exits non-zero if any case did
# not end as expected.
set -euo pipefail
export LC_ALL=C

here="$(cd "$(dirname "$0")" && pwd)"
tools="$(dirname "$here")"
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT

export HOME="$root/home"
export GH_TOKEN=
export GH_HOST=stub.invalid
export TSUBURU_SIGNING_DIR="$root/keys"
export STUB="$root/stub"
mkdir -p "$HOME" "$TSUBURU_SIGNING_DIR" "$root/bin" "$root/fixtures"

openssl genpkey -algorithm ed25519 -out "$TSUBURU_SIGNING_DIR/releases.key" 2> /dev/null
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

listing() {
  {
    for file in "$STUB/assets"/*; do
      [ -e "$file" ] || continue
      asset_json "$(basename "$file")"
    done
    [ -f "$STUB/duplicate" ] && asset_json "$(cat "$STUB/duplicate")"
    true
  } | jq -s '{tag_name: "corpus", assets: .}'
}

case "${1:-} ${2:-}" in
  "api repos/stub/corpus/releases/tags/corpus")
    shift 2
    [ "${1:-}" = --jq ] || { echo "stub gh: api without --jq" >&2; exit 97; }
    listing | jq -r "$2"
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
      cp "$file" "$STUB/assets/$(basename "$file")"
    done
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

# A fresh release holding the named shards, and nothing else.
release() {
  rm -rf "$STUB"
  mkdir -p "$STUB/assets" "$STUB/digests" "$STUB/states" "$STUB/corrupt"
  : > "$STUB/calls.log"
  local name
  for name in "$@"; do cp "$root/fixtures/$name" "$STUB/assets/$name"; done
}

# The list sign-corpus.sh should write for the named shards.
expected_list() {
  local name
  for name in "$@"; do printf '%s  %s\n' "$(sha256_of "$root/fixtures/$name")" "$name"; done | sort -k 2
}

# Puts list text $1 on the release, signed with the throwaway key.
put_signed_list() {
  printf '%s' "$1" > "$STUB/assets/SHA256SUMS"
  openssl pkeyutl -sign -inkey "$TSUBURU_SIGNING_DIR/releases.key" -rawin \
    -in "$STUB/assets/SHA256SUMS" -out "$STUB/assets/SHA256SUMS.sig"
}

release_list_verifies() {
  openssl pkeyutl -verify -pubin -inkey "$TSUBURU_SIGNING_DIR/releases.pub" -rawin \
    -in "$STUB/assets/SHA256SUMS" -sigfile "$STUB/assets/SHA256SUMS.sig" > /dev/null 2>&1
}

uploads() {
  grep -c '^gh release upload' "$STUB/calls.log" || true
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
case_run "first signing (trust on first use)" 0 \
  '[ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B")" ] && release_list_verifies && ! grep -q / "$STUB/assets/SHA256SUMS" && [ "$(uploads)" -eq 1 ]' \
  sign
case_run "verify after signing" 0 "" verify

: > "$STUB/calls.log"
case_run "previous list present and unchanged: no upload" 0 '[ "$(uploads)" -eq 0 ] && grep -q "nothing to upload" "$root/out"' sign

cp "$root/fixtures/$C" "$STUB/assets/$C"
: > "$STUB/calls.log"
case_run "new shard added: signs" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "^new: $C" "$root/out" && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B" "$C")" ]' \
  sign

# A previous signed list holding another digest for B under the same name
# (same 16 leading digits), as a shard replaced on the release would show.
changed_previous() {
  release "$A" "$B"
  local digest forged
  digest="$(sha256_of "$root/fixtures/$B")"
  forged="${digest:0:63}$([ "${digest:63:1}" = 0 ] && echo 1 || echo 0)"
  put_signed_list "$(expected_list "$A" "$B" | sed "s/^$digest/$forged/")
"
}
changed_previous
case_run "changed hash without --replace: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "was signed as" "$root/out"' sign
changed_previous
case_run "changed hash with --replace: signs" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "replaced on purpose: $B" "$root/out" && release_list_verifies' \
  sign --replace "$B"

# A previous signed list naming C, which the release no longer holds.
removed_previous() {
  release "$A" "$B"
  put_signed_list "$(expected_list "$A" "$B" "$C")
"
}
removed_previous
case_run "removed name without --replace: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "is gone from the release" "$root/out"' sign
removed_previous
case_run "removed name with --replace: signs" 0 \
  '[ "$(uploads)" -eq 1 ] && grep -q "withdrawn on purpose: $C" "$root/out" && [ "$(cat "$STUB/assets/SHA256SUMS")" = "$(expected_list "$A" "$B")" ]' \
  sign --replace "$C"

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "--replace naming an unchanged shard: stops" 1 '[ "$(uploads)" -eq 0 ]' sign --replace "$A"

release "$A" "$B"
printf 'not a shard\n' > "$STUB/assets/tsuburu-9.9.9.apk"
case_run "non-.tsd asset: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "which is not a shard" "$root/out"' sign

release "$A" "$B"
printf '%s\n' "$A" > "$STUB/duplicate"
case_run "duplicate name: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "twice" "$root/out"' sign

release "$A" "$B"
printf 'sha256:%s\n' "$(printf 'x' | { sha256sum 2> /dev/null || shasum -a 256; } | cut -d' ' -f1)" > "$STUB/digests/$A"
case_run "digest differs from what GitHub reports: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "GitHub reports" "$root/out"' sign

release "$A" "$B"
printf 'broken in transit\n' > "$STUB/corrupt/$B"
case_run "broken download: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "GitHub reports" "$root/out"' sign

release "$A" "$B"
echo none > "$STUB/digests/$A"
case_run "asset with no digest: stops" 1 '[ "$(uploads)" -eq 0 ] && grep -q "no digest" "$root/out"' sign

release "$A" "$B"
echo starter > "$STUB/states/$B"
case_run "asset not fully uploaded: stops" 1 '[ "$(uploads)" -eq 0 ]' sign

release "$A" "$B"
printf 'nonsense\n' > "$STUB/assets/SHA256SUMS"
printf 'nonsense' > "$STUB/assets/SHA256SUMS.sig"
case_run "a list on the release that does not verify: signs as for the first time" 0 \
  '[ "$(uploads)" -eq 1 ] && release_list_verifies && grep -q "does not verify" "$root/out"' \
  sign

release "$A" "$B"
case_run "--replace without a previous list: stops" 1 '[ "$(uploads)" -eq 0 ]' sign --replace "$A"

# --- sign-corpus.sh verify ---
release "$A" "$B"
case_run "verify without a list: fails" 1 'grep -q "has no signed list" "$root/out"' verify

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "verify a valid signed list: passes" 0 'grep -q "valid signed list of 2 shards" "$root/out"' verify

printf 'changed\n' >> "$STUB/assets/SHA256SUMS"
case_run "verify a list changed after signing: fails" 1 'grep -q "signature" "$root/out"' verify

release "$A"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "verify a list naming a shard the release lacks: fails" 1 'grep -q "$B is listed" "$root/out"' verify

release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
$(sha256_of "$root/fixtures/$A")  tsuburu-9.9.9.apk
"
case_run "verify a signed list with a line that is not a shard: fails" 1 'grep -q "not a valid list" "$root/out"' verify

# --- tools/publish-release.sh stops unless the corpus is signed ---
# It sources the Android SDK next, which this machine does not have: getting
# that far is what "continues" means here.
publish() {
  (cd "$root" && ANDROID_HOME="$root/no-sdk" "$tools/publish-release.sh" v9.9.9 stub/corpus)
}
release "$A" "$B"
put_signed_list "$(expected_list "$A" "$B")
"
case_run "publish-release.sh with the corpus signed: continues" 1 \
  'grep -q "valid signed list" "$root/out" && grep -q "no Android SDK" "$root/out"' publish
release "$A" "$B"
case_run "publish-release.sh with the corpus not signed: stops" 1 \
  'grep -q "run tools/sign-corpus.sh sign stub/corpus" "$root/out" && ! grep -q "no Android SDK" "$root/out"' publish

echo
if [ "$failures" -eq 0 ]; then
  echo "all cases ended as expected"
else
  echo "$failures case(s) did not end as expected"
  exit 1
fi
