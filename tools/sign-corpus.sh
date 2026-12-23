#!/usr/bin/env bash
# Signs the list of shards on a repository's `corpus` release, and checks it.
#
#   tools/sign-corpus.sh sign <owner/repo> [--replace <shard name>]...
#   tools/sign-corpus.sh verify <owner/repo>
#
# The corpus is checked against a signed list, like release files: a copy of
# tsuburu fetches only the shards the release's SHA256SUMS names, each only if
# its bytes come to the listed digest, and only if SHA256SUMS.sig is the
# signature of the key the update checks against. That key is on this machine
# and goes nowhere else, so this runs here, like tools/publish-release.sh.
#
# sign downloads every shard the release holds into a temporary folder, checks
# each against the digest GitHub reports for it, writes SHA256SUMS, signs it,
# uploads the list and the signature, and then runs verify. The release itself
# is the input: it is exactly what every copy downloads.
#
# The first signing trusts what the release holds at that moment (trust on
# first use). Every later signing must match the signed list already on the
# release: a shard name it lists must keep its digest, and must still be
# there. A shard changed or withdrawn on purpose is named with --replace,
# once for each; new shards need nothing. Upload new shards, delete the ones
# no longer wanted, then sign at once: between the delete and the signing,
# copies refuse the corpus as incomplete rather than fetch anything.
#
# verify downloads the list and its signature, checks the signature with the
# key the app checks with (PUBLISHER in crates/tsuburu-update/src/signed.rs,
# read from this checkout), checks every line against the shard grammar, and
# checks that the release holds every listed shard with the listed digest.
# publish-release.sh runs it before anything is signed, and a release is not
# tagged until it passes.
#
# The key folder is TSUBURU_SIGNING_DIR, else ~/.tsuburu-signing; sign reads
# releases.key and releases.pub from it, verify reads nothing from it. Tests
# point TSUBURU_SIGNING_DIR at a throwaway key and set
# TSUBURU_TEST_PUBLISHER_PEM to its public half, which verify then checks with
# in place of the app's key; nothing else should set either.
set -euo pipefail
# Locale-independent ranges, comparisons and sorting.
export LC_ALL=C

TAG=corpus
SUMS=SHA256SUMS
SIGNATURE=SHA256SUMS.sig
# The largest id a shard name may carry: the app reads ids as i32.
ID_MAX=2147483647

die() {
  echo "$*" >&2
  exit 1
}

usage() {
  die "usage: sign-corpus.sh sign <owner/repo> [--replace <shard name>]...
       sign-corpus.sh verify <owner/repo>"
}

sha256_of() {
  local sum
  if command -v sha256sum > /dev/null; then
    sum="$(sha256sum "$1")"
  else
    sum="$(shasum -a 256 "$1")"
  fi
  printf '%s\n' "${sum%% *}"
}

# Succeeds if id $1, already known to be digits, is not above id $2.
id_not_above() {
  [ "${#1}" -lt "${#2}" ] || { [ "${#1}" -eq "${#2}" ] && ! [[ "$1" > "$2" ]]; }
}

# Succeeds if $1 is a shard file name: dialogue-<first>-<last>-<hash>.tsd,
# where <first> and <last> are ASCII decimal digits with no sign and no leading
# zero (a lone 0 is fine), each at most 2147483647, <first> not above <last>,
# and <hash> is exactly 16 lowercase hex digits. Nothing before or after. The
# same grammar as Shard::parse_file_name in crates/tsuburu-dialogue; both are
# tested against tools/testdata/shard-names.txt.
is_shard_name() {
  [[ "$1" =~ ^dialogue-(0|[1-9][0-9]{0,9})-(0|[1-9][0-9]{0,9})-[0-9a-f]{16}\.tsd$ ]] || return 1
  local first="${BASH_REMATCH[1]}" last="${BASH_REMATCH[2]}"
  id_not_above "$first" "$ID_MAX" && id_not_above "$last" "$ID_MAX" && id_not_above "$first" "$last"
}

# Checks the exact bytes of list file $1 before they are signed or believed:
# at least one line, every line `<64 lowercase hex><two spaces><shard name>`
# ending in a newline, each digest starting with the 16 hex digits in its
# name, and no name twice. The app refuses a list that breaks any of these.
check_list() {
  local list="$1" line digest name bad=0 lines=0
  [ -s "$list" ] || { echo "$list names no shards" >&2; return 1; }
  # `read` drops NUL bytes, which would let a line pass here that the app
  # refuses.
  tr -d '\000' < "$list" | cmp -s - "$list" || { echo "$list holds a NUL byte" >&2; return 1; }
  [ "$(tail -c 1 "$list" | od -An -tx1 | tr -d ' \n')" = 0a ] || {
    echo "$list does not end a line" >&2
    return 1
  }
  while IFS= read -r line; do
    lines=$((lines + 1))
    if ! [[ "$line" =~ ^([0-9a-f]{64})\ \ (.*)$ ]]; then
      printf 'not a line of a shard list: %q\n' "$line" >&2
      bad=1
      continue
    fi
    digest="${BASH_REMATCH[1]}"
    name="${BASH_REMATCH[2]}"
    if ! is_shard_name "$name"; then
      printf 'not a shard name: %q\n' "$name" >&2
      bad=1
    elif [ "${digest:0:16}" != "${name: -20:16}" ]; then
      echo "$name does not come to the digest listed for it" >&2
      bad=1
    fi
  done < "$list"
  [ "$(cut -c 67- "$list" | sort | uniq -d)" = "" ] || {
    echo "listed twice: $(cut -c 67- "$list" | sort | uniq -d | tr '\n' ' ')" >&2
    bad=1
  }
  [ "$lines" -gt 0 ] || bad=1
  return "$bad"
}

# Writes `name<TAB>digest<TAB>state` for every asset of the release to $1.
# @tsv escapes a tab or newline inside a name, so each asset is one line, and
# a missing field is written as `none`: `read` would merge two tabs in a row.
release_assets() {
  gh api "repos/$repo/releases/tags/$TAG" \
    --jq '.assets[] | [.name, (.digest // "none"), (.state // "none")] | @tsv' > "$1"
}

# Succeeds if the list and signature in folder $1 verify with public key
# file $2.
signature_holds() {
  openssl pkeyutl -verify -pubin -inkey "$2" -rawin \
    -in "$1/$SUMS" -sigfile "$1/$SIGNATURE" > /dev/null 2>&1
}

# Writes the key the app checks lists with, as a PEM file, to $1: the 32
# bytes of PUBLISHER in the source, behind the fixed DER header of an Ed25519
# public key.
write_app_key() {
  local source hex
  source="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/crates/tsuburu-update/src/signed.rs"
  [ -r "$source" ] || die "cannot read $source; run this from a checkout of tsuburu."
  hex="$(awk '/^pub(\(crate\))? const PUBLISHER: \[u8; 32\] = \[/ { on = 1; next } on && /^\];/ { exit } on' "$source" \
    | grep -o '0x[0-9a-f][0-9a-f]' | sed 's/^0x//' | tr -d '\n')"
  [ "${#hex}" -eq 64 ] || die "could not read the 32 bytes of PUBLISHER from $source."
  {
    echo "-----BEGIN PUBLIC KEY-----"
    # shellcheck disable=SC2059 # the format is the bytes, as \x escapes
    printf "$(printf '302a300506032b6570032100%s' "$hex" | sed 's/../\\x&/g')" | base64
    echo "-----END PUBLIC KEY-----"
  } > "$1"
}

# Downloads the release's list and signature into folder $1.
download_signed_list() {
  mkdir -p "$1"
  gh release download "$TAG" --repo "$repo" -p "$SUMS" -p "$SIGNATURE" -D "$1" --clobber
}

# Prints the digest list $1 gives for name $2, if any.
listed_digest() {
  awk -v name="$2" 'substr($0, 67) == name { print substr($0, 1, 64); exit }' "$1"
}

needs_key() {
  [ -r "$keys/$1" ] || die "missing $keys/$1"
}

verify() {
  local assets="$work/assets.tsv" key="$work/app.pub" name digest state held listed=0 missing=0
  if [ -n "${TSUBURU_TEST_PUBLISHER_PEM:-}" ]; then
    key="$TSUBURU_TEST_PUBLISHER_PEM"
  else
    write_app_key "$key"
  fi
  release_assets "$assets"
  grep -q "^$SUMS	" "$assets" && grep -q "^$SIGNATURE	" "$assets" || {
    echo "the $TAG release on $repo has no signed list." >&2
    die "run tools/sign-corpus.sh sign $repo first."
  }
  download_signed_list "$work/held"
  signature_holds "$work/held" "$key" || die "$SUMS on the $TAG release of $repo does not carry the publisher's signature."
  check_list "$work/held/$SUMS" || die "$SUMS on the $TAG release of $repo is not a valid list of shards."
  while IFS= read -r line; do
    digest="${line:0:64}"
    name="${line:66}"
    listed=$((listed + 1))
    held="$(awk -F '\t' -v name="$name" '$1 == name && $3 == "uploaded" { print $2; exit }' "$assets")"
    [ "$held" = "sha256:$digest" ] || {
      echo "$name is listed as $digest, but the release holds ${held:-no uploaded file by that name}" >&2
      missing=1
    }
  done < "$work/held/$SUMS"
  [ "$missing" -eq 0 ] || die "the $TAG release does not hold what its signed list names."
  while IFS='	' read -r name digest state; do
    case "$name" in *.tsd) ;; *) continue ;; esac
    [ -n "$(listed_digest "$work/held/$SUMS" "$name")" ] || echo "not in the signed list, never fetched: $name" >&2
  done < "$assets"
  echo "the $TAG release on $repo carries a valid signed list of $listed shards"
}

sign() {
  needs_key releases.key
  needs_key releases.pub
  local assets="$work/assets.tsv" name digest state held shards=0 has_sums=0 has_sig=0 previous=
  release_assets "$assets"

  # --- what the release holds ---
  while IFS='	' read -r name digest state; do
    case "$name" in
      "$SUMS") has_sums=1; continue ;;
      "$SIGNATURE") has_sig=1; continue ;;
    esac
    is_shard_name "$name" || die "$(printf 'the %s release holds %q, which is not a shard; remove it first.' "$TAG" "$name")"
    [ "$state" = uploaded ] || die "$name is $state on the release, not uploaded; wait for it or upload it again."
    [[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || die "GitHub reports no digest for $name; upload it again so it carries one."
    shards=$((shards + 1))
  done < "$assets"
  [ "$shards" -gt 0 ] || die "the $TAG release on $repo holds no shards."
  [ "$(cut -f 1 "$assets" | sort | uniq -d)" = "" ] || die "the release lists a name twice: $(cut -f 1 "$assets" | sort | uniq -d | tr '\n' ' ')"

  # --- the list signed before, if there is one ---
  if [ "$has_sums" -eq 1 ] && [ "$has_sig" -eq 1 ]; then
    download_signed_list "$work/previous"
    if signature_holds "$work/previous" "$keys/releases.pub" && check_list "$work/previous/$SUMS"; then
      previous="$work/previous/$SUMS"
      echo "the release holds a signed list of $(grep -c '' "$previous") shards; the new one must match it"
    else
      echo "!! $SUMS on the release does not verify; signing as if for the first time" >&2
    fi
  elif [ "$has_sums" -eq 1 ] || [ "$has_sig" -eq 1 ]; then
    echo "!! the release holds only one of $SUMS and $SIGNATURE; signing as if for the first time" >&2
  else
    echo "no signed list on the release yet: this signing trusts what it holds now"
  fi

  # --- the shards themselves ---
  mkdir "$work/shards"
  gh release download "$TAG" --repo "$repo" -p '*.tsd' -D "$work/shards"
  [ "$(find "$work/shards" -type f | wc -l | tr -d ' ')" -eq "$shards" ] || die "downloaded a different number of shards than the release lists."
  : > "$work/new"
  while IFS='	' read -r name digest state; do
    case "$name" in "$SUMS" | "$SIGNATURE") continue ;; esac
    [ -f "$work/shards/$name" ] || die "$name was not downloaded."
    held="$(sha256_of "$work/shards/$name")"
    [ "sha256:$held" = "$digest" ] || die "$name downloaded as $held, but GitHub reports $digest; try again."
    printf '%s  %s\n' "$held" "$name" >> "$work/new"
  done < "$assets"
  sort -k 2 "$work/new" > "$work/$SUMS"
  check_list "$work/$SUMS" || die "the list built from the release is not a valid list of shards; nothing was signed."

  # --- against the list signed before ---
  if [ -n "$previous" ]; then
    local problems=0 kept
    while IFS= read -r line; do
      digest="${line:0:64}"
      name="${line:66}"
      kept="$(listed_digest "$work/$SUMS" "$name")"
      [ "$kept" = "$digest" ] && continue
      if replaced "$name"; then
        if [ -n "$kept" ]; then
          echo "replaced on purpose: $name, now $kept"
        else
          echo "withdrawn on purpose: $name"
        fi
        continue
      fi
      if [ -z "$kept" ]; then
        echo "$name was in the signed list and is gone from the release" >&2
      else
        echo "$name was signed as $digest and the release now holds $kept" >&2
      fi
      problems=1
    done < "$previous"
    [ "$problems" -eq 0 ] || die "the release does not match the list signed before. If that is on purpose, name each shard with --replace <name>; otherwise find out what changed it."
    while IFS= read -r name; do
      [ -n "$name" ] || continue
      digest="$(listed_digest "$previous" "$name")"
      { [ -n "$digest" ] && [ "$(listed_digest "$work/$SUMS" "$name")" != "$digest" ]; } \
        || die "--replace $name: the signed list does not hold $name with another digest than the release does."
    done <<< "$replace"
    while IFS= read -r line; do
      name="${line:66}"
      [ -n "$(listed_digest "$previous" "$name")" ] || echo "new: $name"
    done < "$work/$SUMS"
  elif [ -n "$replace" ]; then
    die "--replace needs a signed list on the release to replace from."
  fi

  # --- sign and upload ---
  if [ -n "$previous" ] && cmp -s "$previous" "$work/$SUMS"; then
    echo "the release already holds this list, signed; nothing to upload"
  else
    openssl pkeyutl -sign -inkey "$keys/releases.key" -rawin -in "$work/$SUMS" -out "$work/$SIGNATURE"
    signature_holds "$work" "$keys/releases.pub" || die "the signature just made does not verify with releases.pub; nothing was uploaded."
    (cd "$work" && gh release upload "$TAG" "$SUMS" "$SIGNATURE" --repo "$repo" --clobber)
    echo "signed and uploaded a list of $shards shards"
  fi

  # --- that the release holds what was signed ---
  verify
}

# Succeeds if $1 was named with --replace.
replaced() {
  [ -n "$replace" ] && printf '%s\n' "$replace" | grep -qxF -- "$1"
}

main() {
  [ $# -ge 2 ] || usage
  action="$1"
  repo="$2"
  shift 2
  replace=
  while [ $# -gt 0 ]; do
    case "$1" in
      --replace)
        [ $# -ge 2 ] || usage
        [ "$action" = sign ] || usage
        replace="${replace:+$replace
}$2"
        shift 2
        ;;
      *) usage ;;
    esac
  done
  keys="${TSUBURU_SIGNING_DIR:-$HOME/.tsuburu-signing}"
  umask 077
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  case "$action" in
    sign) sign ;;
    verify) verify ;;
    *) usage ;;
  esac
}

# Sourced by the dry run for its grammar check; run, it does the work.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
