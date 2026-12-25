#!/usr/bin/env bash
# Signs the list of shards on a repository's `corpus` release, and checks it.
#
#   tools/sign-corpus.sh sign <owner/repo> [--first-signing] [--replace <shard name>]... [--new-count <n>]
#   tools/sign-corpus.sh verify <owner/repo>
#   tools/sign-corpus.sh check-anchor [--require]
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
# The repository anchor is the last list and signature sign uploaded, kept as
# tools/corpus/SHA256SUMS and tools/corpus/SHA256SUMS.sig in this checkout and
# committed. Before the first signing there is none. When it is there, it must
# be two plain files (not symbolic links), verify with the app's key and be a
# valid list, or sign, verify and check-anchor stop before anything is
# fetched. When this checkout is a git repository whose history holds an
# anchor that its working tree lacks, they stop too: run them from a checkout
# that carries tools/corpus.
#
# The first signing trusts what the release holds at that moment (trust on
# first use), and only happens on purpose: it needs --first-signing, which is
# refused once tools/corpus records a list, and is only for a corpus that was
# never signed. Without an anchor and without --first-signing, sign stops when
# the release has no signed list, only one of SHA256SUMS and SHA256SUMS.sig,
# or a pair that does not verify. With or without --first-signing, sign also
# stops when the release carries a list that verifies but tools/corpus records
# none, rather than take that list from the release.
#
# Every later signing must match the anchor: a shard name it lists must keep
# its digest, and must still be there. A shard changed or withdrawn on purpose
# is named with --replace, once for each. Shard names the anchor does not hold
# are printed as "new: <name>", and sign stops unless --new-count gives their
# number, so a shard nobody meant to add is not signed unseen. When the
# release carries a list that verifies, it must be the anchor byte for byte,
# or sign stops before any shard is downloaded. When the release has lost its
# list, or holds one that does not verify, sign holds the new list to the
# anchor alone, so no --first-signing is needed to put it back. Upload new
# shards, delete the ones no longer wanted, then sign at once: between the
# delete and the signing, copies refuse the corpus as incomplete rather than
# fetch anything.
#
# As soon as a new list is uploaded, sign writes it into tools/corpus and
# prints the git commands that commit it, and then runs verify. So when that
# verify fails or the run is cut short, the anchor and the release already
# hold the same pair, and signing again without --replace or --new-count
# finds nothing to upload. When the list is unchanged and nothing is uploaded,
# tools/corpus is left as it is.
#
# verify downloads the list and its signature, checks the signature with the
# key the app checks with (PUBLISHER in crates/tsuburu-update/src/signed.rs,
# read from this checkout), checks every line against the shard grammar, and
# checks that the release holds every listed shard with the listed digest.
# When tools/corpus records a list, the release's pair must be that anchor
# byte for byte; when it records none, verify says so and checks the release
# on its own. publish-release.sh runs it before anything is signed, and a
# release is not tagged until it passes. Inside publish-release.sh it also
# stops, before anything is fetched, unless the anchor is there, tracked by
# git and committed unchanged.
#
# check-anchor checks only the anchor in this checkout, with no network: the
# same checks sign and verify make before anything is fetched, the history
# check included. It passes with a notice when there is no anchor yet, unless
# --require is given; CI runs it with --require.
#
# Both sign and verify list the release's assets page by page and stop if
# that count differs from the assets the release itself names.
#
# The key folder is TSUBURU_SIGNING_DIR, else ~/.tsuburu-signing; sign reads
# releases.key and releases.pub from it, and stops before anything is
# downloaded unless releases.pub is the app's key; verify and check-anchor
# read nothing from it. Tests point TSUBURU_SIGNING_DIR at a throwaway key and
# set TSUBURU_TEST_PUBLISHER_PEM to its public half, which all three then
# check with in place of the app's key, saying so on stderr; nothing else
# should set either. publish-release.sh sets TSUBURU_CORPUS_GATE when it runs
# verify, and the test key is refused while that is set.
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
  die "usage: sign-corpus.sh sign <owner/repo> [--first-signing] [--replace <shard name>]... [--new-count <n>]
       sign-corpus.sh verify <owner/repo>
       sign-corpus.sh check-anchor [--require]"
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
# The assets come page by page, and their count must be the one the release
# itself gives, so a listing cut short stops here.
release_assets() {
  local id named listed
  gh api "repos/$repo/releases/tags/$TAG" --jq '.id, (.assets | length)' > "$work/release"
  { read -r id && read -r named; } < "$work/release" || die "could not read the $TAG release on $repo."
  [[ "$id" =~ ^[0-9]+$ ]] && [[ "$named" =~ ^[0-9]+$ ]] || die "could not read the $TAG release on $repo."
  gh api --paginate "repos/$repo/releases/$id/assets?per_page=100" \
    --jq '.[] | [.name, (.digest // "none"), (.state // "none")] | @tsv' > "$1"
  listed="$(wc -l < "$1" | tr -d ' ')"
  [ "$listed" -eq "$named" ] || die "the $TAG release names $named assets, but listing them page by page gives $listed; try again."
}

# Succeeds if the list and signature in folder $1 verify with public key
# file $2. When they do not, says what openssl said.
signature_holds() {
  local said
  said="$(openssl pkeyutl -verify -pubin -inkey "$2" -rawin \
    -in "$1/$SUMS" -sigfile "$1/$SIGNATURE" 2>&1)" && return 0
  printf '%s\n' "$said" | sed 's/^/  openssl: /' >&2
  return 1
}

# Prints the root of the checkout this script is in.
checkout_root() {
  cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd
}

# Writes the key the app checks lists with, as a PEM file, to $1: the 32
# bytes of PUBLISHER in the source, behind the fixed DER header of an Ed25519
# public key.
write_app_key() {
  local source hex
  source="$(checkout_root)/crates/tsuburu-update/src/signed.rs"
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

# Writes the key lists are checked with, as a PEM file, to $1: the app's,
# or the test key in its place, which is refused inside publish-release.sh.
write_publisher_key() {
  if [ -z "${TSUBURU_TEST_PUBLISHER_PEM:-}" ]; then
    write_app_key "$1"
    return
  fi
  [ -z "${TSUBURU_CORPUS_GATE:-}" ] \
    || die "TSUBURU_TEST_PUBLISHER_PEM is set; it is for tests only and refused while publish-release.sh checks the corpus. Unset it and run again."
  {
    echo "!! TSUBURU_TEST_PUBLISHER_PEM is set: checking with $TSUBURU_TEST_PUBLISHER_PEM,"
    echo "!! not with the key copies of tsuburu check with. For tests only."
  } >&2
  cp "$TSUBURU_TEST_PUBLISHER_PEM" "$1"
}

# Succeeds if public key files $1 and $2 hold the same key.
same_key() {
  openssl pkey -pubin -in "$1" -outform DER -out "$work/key-a.der" || die "cannot read the public key $1."
  openssl pkey -pubin -in "$2" -outform DER -out "$work/key-b.der" || die "cannot read the public key $2."
  cmp -s "$work/key-a.der" "$work/key-b.der"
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

# Succeeds if folders $1 and $2 hold the same list and signature, byte for byte.
same_pair() {
  cmp -s "$1/$SUMS" "$2/$SUMS" && cmp -s "$1/$SIGNATURE" "$2/$SIGNATURE"
}

# Prints, on stderr, how to take the release's pair as the anchor.
how_to_take_release_pair() {
  {
    echo "To take the release's pair as the anchor, from any folder:"
    printf '  gh release download %s --repo %s -p %s -p %s -D %q --clobber\n' "$TAG" "${repo:-<owner/repo>}" "$SUMS" "$SIGNATURE" "$anchor"
    printf '  %q verify %s\n' "$root/tools/sign-corpus.sh" "${repo:-<owner/repo>}"
    echo "then commit the two files:"
    print_commit_steps
  } >&2
}

print_commit_steps() {
  printf '  git -C %q add tools/corpus/%s tools/corpus/%s\n' "$root" "$SUMS" "$SIGNATURE"
  printf '  git -C %q commit -m "chore(corpus): record the signed corpus list" -- tools/corpus/%s tools/corpus/%s\n' "$root" "$SUMS" "$SIGNATURE"
}

# Says, and stops, that the release's list and the anchor are different
# signed lists, and how to go on when the release's is the later signing.
anchor_disagrees() {
  {
    echo "the $TAG release list and the repository anchor in tools/corpus disagree; $1"
    echo "Compare the two lists: download the release's $SUMS into a temporary folder"
    printf '(gh release download %s --repo %s -p %s -D <folder>) and diff it with %q.\n' "$TAG" "$repo" "$SUMS" "$anchor/$SUMS"
    echo "If the release's pair is the later signing, for example a signing whose anchor was never committed:"
  } >&2
  how_to_take_release_pair
  die "Otherwise find out what changed the release before going on."
}

# Says, and stops, that the anchor cannot be used as it is, and how to take
# the release's pair instead when a repository was named.
anchor_unusable() {
  echo "$1" >&2
  [ -z "$repo" ] || how_to_take_release_pair
  exit 1
}

# Sets has_anchor to 1 if tools/corpus holds a list and its signature, once
# both verify with the publisher's key and the list is a valid list of
# shards, and copies them to $anchor_copy, which is what is used from then on;
# stops if they do not, if only one of them is there, or if tools/corpus or
# either file is a symbolic link.
check_anchor() {
  has_anchor=0
  if [ -L "$anchor" ] || [ -L "$anchor/$SUMS" ] || [ -L "$anchor/$SIGNATURE" ]; then
    die "tools/corpus in $root, or a file in it, is a symbolic link; the anchor is the two plain files git tracks there. Restore them from git before going on."
  fi
  [ -e "$anchor/$SUMS" ] || [ -e "$anchor/$SIGNATURE" ] || return 0
  { [ -f "$anchor/$SUMS" ] && [ -f "$anchor/$SIGNATURE" ]; } \
    || anchor_unusable "tools/corpus holds only one of $SUMS and $SIGNATURE; restore both from git, or take the release's pair if that is the last signing, before going on."
  mkdir "$anchor_copy" && cp "$anchor/$SUMS" "$anchor/$SIGNATURE" "$anchor_copy/" \
    || die "cannot read the repository anchor in $anchor."
  signature_holds "$anchor_copy" "$publisher" \
    || anchor_unusable "the repository anchor in tools/corpus does not verify with the key copies of tsuburu check with; restore it from git, or take the release's pair if that is the last signing, before going on."
  check_list "$anchor_copy/$SUMS" \
    || anchor_unusable "the repository anchor in tools/corpus is not a valid list of shards; restore it from git, or take the release's pair if that is the last signing, before going on."
  has_anchor=1
}

# Succeeds if this checkout is the top of a git repository. What git said
# when it failed is kept in $work/git-errors.
in_git_checkout() {
  local cdup
  command -v git > /dev/null || return 1
  cdup="$(git -C "$root" rev-parse --show-cdup 2> "$work/git-errors")" || return 1
  [ -z "$cdup" ]
}

# Stops if there is no anchor while the git history of this checkout holds
# one: a checkout cut before the anchor was committed would otherwise look
# like a corpus that was never signed. --full-history, because a path-limited
# walk otherwise follows only one parent of a merge, and so never reaches the
# side parent where `git stash -u` keeps untracked files; --reflog, because
# --all reaches only the newest stash and the older ones live in its reflog.
check_anchor_history() {
  local found
  [ "$has_anchor" -eq 0 ] || return 0
  in_git_checkout || return 0
  found="$(git -C "$root" rev-list --full-history -n 1 --all --reflog -- "tools/corpus/$SUMS")" \
    || die "could not read the git history of $root."
  [ -z "$found" ] \
    || die "the git history of $root records a signed list in tools/corpus (commit ${found:0:12}), but its working tree has none; run this from a checkout that carries tools/corpus, such as an up-to-date main."
}

# Succeeds if both anchor files are tracked by git and committed unchanged.
anchor_committed() {
  in_git_checkout \
    && git -C "$root" ls-files --error-unmatch -- "tools/corpus/$SUMS" "tools/corpus/$SIGNATURE" > /dev/null 2>&1 \
    && git -C "$root" diff --quiet HEAD -- tools/corpus
}

# Inside publish-release.sh: stops unless the anchor is there and committed.
check_anchor_for_gate() {
  if ! in_git_checkout; then
    # A checkout git refuses (ownership, a broken gitdir) has a .git, and
    # git's own message names the cause the stop below would hide.
    { [ -e "$root/.git" ] && [ -s "$work/git-errors" ]; } && cat "$work/git-errors" >&2
    die "$root is not the top of a git checkout; run publish-release.sh from a git checkout that carries the tag."
  fi
  if [ "$has_anchor" -eq 0 ]; then
    echo "no signed list is recorded in tools/corpus of $root, and a release needs one." >&2
    echo "If the corpus was never signed, run tools/sign-corpus.sh sign $repo --first-signing first." >&2
    how_to_take_release_pair
    exit 1
  fi
  anchor_committed && return 0
  echo "tools/corpus in $root holds a signed list that is not committed, or differs from the one committed." >&2
  echo "Commit the two files, or restore them from git, then run this again:" >&2
  print_commit_steps >&2
  exit 1
}

# Writes the list and signature in $work into tools/corpus, with the usual
# file modes rather than this script's umask, checks that it holds them, and
# says how to commit them.
record_anchor() {
  (
    umask 022 \
      && mkdir -p "$anchor" \
      && rm -f "$anchor/$SUMS.new" "$anchor/$SIGNATURE.new" \
      && cat "$work/$SUMS" > "$anchor/$SUMS.new" \
      && cat "$work/$SIGNATURE" > "$anchor/$SIGNATURE.new" \
      && mv "$anchor/$SUMS.new" "$anchor/$SUMS" \
      && mv "$anchor/$SIGNATURE.new" "$anchor/$SIGNATURE"
  ) && same_pair "$work" "$anchor" || {
    echo "the list was uploaded, but writing it to $anchor failed. Fix that first." >&2
    how_to_take_release_pair
    exit 1
  }
  echo "wrote the signed list to tools/corpus; record it with:"
  print_commit_steps
}

needs_key() {
  [ -r "$keys/$1" ] || die "missing $keys/$1"
}

verify() {
  local assets="$work/assets.tsv" line name digest state held listed=0 missing=0
  release_assets "$assets"
  grep -q "^$SUMS	" "$assets" && grep -q "^$SIGNATURE	" "$assets" || {
    echo "the $TAG release on $repo has no signed list." >&2
    die "run tools/sign-corpus.sh sign $repo first."
  }
  download_signed_list "$work/held"
  signature_holds "$work/held" "$publisher" || die "$SUMS on the $TAG release of $repo does not carry the publisher's signature."
  check_list "$work/held/$SUMS" || die "$SUMS on the $TAG release of $repo is not a valid list of shards."
  if [ "$expected" = "$anchor_copy" ]; then
    same_pair "$work/held" "$expected" || anchor_disagrees "the release was not checked any further."
  elif [ -n "$expected" ]; then
    same_pair "$work/held" "$expected" \
      || die "the $TAG release list and $expected_what disagree; find out which one changed before going on."
  fi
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
  if [ "$expected" = "$anchor_copy" ]; then
    echo "the $TAG release list is the one recorded in tools/corpus"
  elif [ -n "$expected" ]; then
    echo "the $TAG release list is $expected_what"
  else
    echo "no signed list is recorded in tools/corpus; checked the release on its own" >&2
  fi
}

sign() {
  needs_key releases.key
  needs_key releases.pub
  same_key "$keys/releases.pub" "$publisher" \
    || die "$keys/releases.pub is not the key copies of tsuburu check with; nothing was downloaded or signed."
  [ "$has_anchor" -eq 0 ] || [ "$first_signing" -eq 0 ] \
    || die "tools/corpus already records a signed list; --first-signing is only for a corpus that was never signed. Sign without it."
  local assets="$work/assets.tsv" line name digest state held shards=0 has_sums=0 has_sig=0 previous=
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

  # --- the list signed before ---
  local found release_verifies=0
  if [ "$has_sums" -eq 1 ] && [ "$has_sig" -eq 1 ]; then
    download_signed_list "$work/previous"
    if signature_holds "$work/previous" "$publisher" && check_list "$work/previous/$SUMS"; then
      release_verifies=1
    fi
    found="a $SUMS and $SIGNATURE that do not verify"
  elif [ "$has_sums" -eq 1 ]; then
    found="$SUMS without $SIGNATURE"
  elif [ "$has_sig" -eq 1 ]; then
    found="$SIGNATURE without $SUMS"
  else
    found="no signed list"
  fi
  # The anchor in tools/corpus is the list signed before. The release's own
  # list must be the same bytes; when the release has lost it, the anchor
  # alone is what the new list is held to.
  if [ "$has_anchor" -eq 1 ]; then
    if [ "$release_verifies" -eq 1 ]; then
      same_pair "$work/previous" "$anchor_copy" \
        || anchor_disagrees "no shard was downloaded and nothing was signed."
      echo "the release holds the signed list recorded in tools/corpus, of $(grep -c '' "$anchor_copy/$SUMS") shards; the new one must match it"
    else
      echo "the release holds $found; the new list must match the one recorded in tools/corpus" >&2
    fi
    previous="$anchor_copy/$SUMS"
  elif [ "$release_verifies" -eq 1 ]; then
    echo "the release carries a signed list that verifies, but tools/corpus records none, and signing does not take the list from the release." >&2
    echo "If that list is the one signed here, take it as the anchor, then sign again." >&2
    how_to_take_release_pair
    exit 1
  elif [ "$first_signing" -eq 1 ]; then
    echo "!! first signing: the release holds $found; this signing trusts every shard it holds now" >&2
  else
    echo "the release holds $found, so there is nothing to match the new list against." >&2
    die "If the corpus was never signed, run again with --first-signing; it trusts every shard the release holds now. If it was signed before, run this from a checkout that carries its tools/corpus, such as an up-to-date main."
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
        || die "--replace $name: the signed list does not hold $name with another digest than the release does; if an earlier run already uploaded this change, sign again without --replace."
    done <<< "$replace"
    local added=0
    while IFS= read -r line; do
      name="${line:66}"
      [ -z "$(listed_digest "$previous" "$name")" ] || continue
      echo "new: $name"
      added=$((added + 1))
    done < "$work/$SUMS"
    if [ -z "$new_count" ] && [ "$added" -gt 0 ]; then
      die "the release holds $added shard name(s) the signed list does not, printed above as new; if each belongs there, run again with --new-count $added, otherwise remove it from the release. Nothing was signed."
    fi
    if [ -n "$new_count" ] && [ "$new_count" -lt "$added" ]; then
      die "--new-count $new_count, but the release holds $added shard name(s) the signed list does not, printed above as new; find out which one you did not expect. Nothing was signed."
    fi
    if [ -n "$new_count" ] && [ "$new_count" -gt "$added" ]; then
      die "--new-count $new_count, but the release holds only $added shard name(s) the signed list does not; nothing unexpected is there. Check the count, or whether an earlier run already uploaded and anchored them; then sign again without --new-count. Nothing was signed."
    fi
  fi

  # --- sign, upload, and record the anchor ---
  if [ "$release_verifies" -eq 1 ] && cmp -s "$previous" "$work/$SUMS"; then
    echo "the release already holds this list, signed; nothing to upload"
    if in_git_checkout && ! anchor_committed; then
      echo "tools/corpus holds it, but it is not committed; record it with:"
      print_commit_steps
    fi
  else
    openssl pkeyutl -sign -inkey "$keys/releases.key" -rawin -in "$work/$SUMS" -out "$work/$SIGNATURE"
    signature_holds "$work" "$publisher" || die "the signature just made does not verify with the key copies of tsuburu check with; nothing was uploaded."
    (cd "$work" && gh release upload "$TAG" "$SUMS" "$SIGNATURE" --repo "$repo" --clobber)
    echo "signed and uploaded a list of $shards shards"
    if [ "$has_anchor" -eq 1 ] && same_pair "$work" "$anchor_copy"; then
      echo "tools/corpus already records this list"
    else
      record_anchor
    fi
    expected="$work"
    expected_what="the list just signed"
  fi

  # --- that the release holds what was signed ---
  verify
}

# Says whether the anchor holds, for check-anchor; with --require, stops when
# there is none.
report_anchor() {
  if [ "$has_anchor" -eq 1 ]; then
    echo "tools/corpus records a signed list of $(grep -c '' "$anchor_copy/$SUMS") shards that verifies with the key copies of tsuburu check with"
  elif [ "$require_anchor" -eq 1 ]; then
    die "no signed list is recorded in tools/corpus of $root, and --require needs one; restore tools/corpus from git."
  else
    echo "no signed list is recorded in tools/corpus yet; nothing to check" >&2
  fi
}

# Succeeds if $1 was named with --replace.
replaced() {
  [ -n "$replace" ] && grep -qxF -- "$1" <<< "$replace"
}

main() {
  [ $# -ge 1 ] || usage
  action="$1"
  shift
  repo=
  case "$action" in
    sign | verify)
      [ $# -ge 1 ] || usage
      repo="$1"
      shift
      ;;
    check-anchor) ;;
    *) usage ;;
  esac
  replace=
  new_count=
  first_signing=0
  require_anchor=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --first-signing)
        [ "$action" = sign ] || usage
        first_signing=1
        shift
        ;;
      --require)
        [ "$action" = check-anchor ] || usage
        require_anchor=1
        shift
        ;;
      --replace)
        [ $# -ge 2 ] || usage
        [ "$action" = sign ] || usage
        replace="${replace:+$replace
}$2"
        shift 2
        ;;
      --new-count)
        [ $# -ge 2 ] || usage
        [ "$action" = sign ] && [ -z "$new_count" ] || usage
        [[ "$2" =~ ^(0|[1-9][0-9]{0,5})$ ]] || die "--new-count takes the number of new shard names, not $(printf '%q' "$2")."
        new_count="$2"
        shift 2
        ;;
      *) usage ;;
    esac
  done
  [ "$first_signing" -eq 0 ] || [ -z "$replace" ] \
    || die "--replace compares with a signed list, and --first-signing is for a release without one; use one or the other."
  [ "$first_signing" -eq 0 ] || [ -z "$new_count" ] \
    || die "--new-count compares with a signed list, and --first-signing is for a release without one; use one or the other."
  keys="${TSUBURU_SIGNING_DIR:-$HOME/.tsuburu-signing}"
  umask 077
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  publisher="$work/publisher.pub"
  root="$(checkout_root)"
  anchor="$root/tools/corpus"
  anchor_copy="$work/anchor"
  expected=
  expected_what=
  write_publisher_key "$publisher"
  check_anchor
  check_anchor_history
  [ -z "${TSUBURU_CORPUS_GATE:-}" ] || check_anchor_for_gate
  [ "$has_anchor" -eq 0 ] || expected="$anchor_copy"
  case "$action" in
    sign) sign ;;
    verify) verify ;;
    check-anchor) report_anchor ;;
  esac
}

# Sourced by the dry run for its grammar check; run, it does the work.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
