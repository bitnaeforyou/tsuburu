#!/usr/bin/env bash
# Finishes a release from this machine.
#
# Two things cannot be done where the rest is built, and both are here for the
# same reason: the keys are on this machine and are not going anywhere else.
# The Android package has to be signed with the key Android will accept, and
# the list of what each file should come to has to be signed with the key the
# update checks against - which is only worth anything as long as whoever
# takes the publishing account cannot sign with it.
#
#   tools/publish-release.sh v0.4.0 owner/repo
#
# Run it after the build that makes everything else has finished, and after
# `tools/build-apk.sh build`, which leaves the unsigned APK where this looks,
# with the BUILD-INFO beside it that has to name this tag, its commit and
# version, and the APK's digest.
#
# Push the tag to origin only. Pushing it to the mirror as well uploads the
# commits as they are written here - name and address and all - into the public
# repository; the mirror's workflow rewrites the tag afterwards, which unlinks
# them without deleting them, and they stay readable to anyone holding a hash.
# The workflow carries the tag across by itself.
#
# Run it again after *any* push of the tag, including a forced one. A tag push
# starts the release build over, and that build writes its own SHA256SUMS over
# this one - leaving a list that does not mention the Android package and a
# signature over a file that is no longer there. Every copy out there then
# refuses to update, which is the safe direction but is still broken.
#
# Before anything else, the `corpus` release on owner/repo has to carry a
# valid signed list of its shards, the same bytes as the anchor in
# tools/corpus, which this checkout must carry, tracked and committed
# unchanged (tools/sign-corpus.sh verify).
#
# Before anything is signed or uploaded, the tag on owner/repo is checked to
# hold the same source as the tag in the checkout this runs in (the mirror
# rewrites authorship and, for a tag carrying .github/mirror-hidden-paths,
# drops the paths mirror_hidden_paths below names, so its tree is this tag's
# tree without them), and every file SHA256SUMS
# lists, apart from the Android package made here, is downloaded and checked
# to come to what the list says and to carry a build provenance attestation
# from the release workflow of owner/repo, run for that commit and tag. The
# signature says the list is ours; this is what makes the list worth signing.
# Releases built before that workflow attested its files carry no
# attestations, and the check refuses them. Those tags (up to v0.6.19) were
# later moved to filtered commits on the mirror, so the source check refuses
# them first and TSUBURU_ALLOW_UNATTESTED has no tag left to apply to; it is
# still refused for a tag whose own release workflow attests.
set -euo pipefail

# Prints the build's SHA256SUMS (file $1) with every Android package line
# replaced by $3, the line for the one just signed for version $2. Stops on
# any name the release build does not make, and on any it makes that is
# missing: what is signed next is the list every copy trusts, so nothing
# unexpected may ride along in it and nothing a copy looks for may be absent.
# Only the text-mode `sha256sum` line is taken (64 hex digits, two spaces,
# name) and a name may appear once: the updater splits on two spaces and
# takes the first match, so any other spelling would be signed yet unreadable.
merge_sums() {
  local sums="$1" version="$2" apk_line="$3"
  awk -v version="$version" '
    BEGIN {
      expected["compose.yaml"]
      expected["tsuburu-aarch64-apple-darwin.zip"]
      expected["tsuburu-x86_64-apple-darwin.zip"]
      expected["tsuburu-x86_64-pc-windows-msvc.zip"]
      expected["tsuburu-x86_64-unknown-linux-gnu.tar.gz"]
      expected["tsuburu-" version "-unsigned.ipa"]
    }
    {
      # BSD awk has no reliable {64}, hence the length check.
      digest = substr($0, 1, 64)
      name = substr($0, 67)
      if (length(digest) != 64 || digest !~ /^[0-9a-f]+$/ || substr($0, 65, 2) != "  " || name == "") {
        printf "malformed line in SHA256SUMS: %s\n", $0 > "/dev/stderr"
        bad = 1
        next
      }
      if (name in listed) {
        printf "listed twice in SHA256SUMS: %s\n", name > "/dev/stderr"
        bad = 1
        next
      }
      listed[name] = 1
      if (name ~ /\.apk$/) next
      if (name in expected) { seen[name] = 1; print; next }
      printf "unexpected file in SHA256SUMS: %s\n", name > "/dev/stderr"
      bad = 1
    }
    END {
      for (name in expected) {
        if (!(name in seen)) {
          printf "missing from SHA256SUMS: %s\n", name > "/dev/stderr"
          bad = 1
        }
      }
      exit bad
    }
  ' "$sums" || return 1
  printf '%s\n' "$apk_line"
}

# Prints the commit the tag $tag on $repo points at, following annotated tags.
release_commit() {
  local object type sha
  object="$(gh api "repos/$repo/git/ref/tags/$tag" --jq '.object.type + " " + .object.sha')" || return 1
  type="${object%% *}"
  sha="${object#* }"
  while [ "$type" = tag ]; do
    object="$(gh api "repos/$repo/git/tags/$sha" --jq '.object.type + " " + .object.sha')" || return 1
    type="${object%% *}"
    sha="${object#* }"
  done
  [ "$type" = commit ] || {
    echo "$tag on $repo points at a $type, not a commit" >&2
    return 1
  }
  printf '%s\n' "$sha"
}

# The paths the Mirror workflow drops from what it publishes. Kept here, not
# read from the tag: the check below must not take what it may ignore from the
# commit it checks, or one line added to the list in a later commit would let a
# mirror tree through that nobody built here. Changing the set takes an edit to
# this script, and a tag whose list says otherwise is refused.
mirror_hidden_paths=(CLAUDE.md .claude/ docs/context/ docs/plans/ docs/superpowers/ paseo.json)
hidden_paths_file=.github/mirror-hidden-paths

# Succeeds if the commit $tag points at carries $hidden_paths_file, which marks
# a tag the Mirror workflow publishes without those paths.
tag_hides_paths() {
  git cat-file -e "refs/tags/$tag^{commit}:$hidden_paths_file" 2> /dev/null
}

# Stops unless $hidden_paths_file in $tag names exactly mirror_hidden_paths,
# line for line apart from comments and blank lines, and names the lines that
# differ. Any other spelling (a trailing space, a CR, `./`, `literal:`) is a
# difference too: filter-repo might read it otherwise than this script.
check_hidden_list() {
  local listed="$work/hidden-listed" expected="$work/hidden-expected" duplicates extra missing line
  git show "refs/tags/$tag^{commit}:$hidden_paths_file" > "$work/hidden-paths" || return 1
  awk '!/^#/ && $0 != ""' "$work/hidden-paths" | LC_ALL=C sort > "$listed"
  printf '%s\n' "${mirror_hidden_paths[@]}" | LC_ALL=C sort > "$expected"
  cmp -s "$listed" "$expected" && return 0
  # comm pairs a spare copy with nothing, so duplicates are taken out first
  # and named as such rather than as an extra line.
  duplicates="$(LC_ALL=C uniq -d "$listed")"
  extra="$(LC_ALL=C uniq "$listed" | LC_ALL=C comm -23 - "$expected")"
  missing="$(LC_ALL=C uniq "$listed" | LC_ALL=C comm -13 - "$expected")"
  echo "$hidden_paths_file in $tag does not list what this script expects the mirror to drop." >&2
  [ -z "$duplicates" ] || printf '%s\n' "$duplicates" | while IFS= read -r line; do
    printf '  listed more than once: %q\n' "$line" >&2
  done
  [ -z "$extra" ] || printf '%s\n' "$extra" | while IFS= read -r line; do
    printf '  listed there, not here: %q\n' "$line" >&2
  done
  [ -z "$missing" ] || printf '%s\n' "$missing" | while IFS= read -r line; do
    printf '  expected here, not listed there: %q\n' "$line" >&2
  done
  echo "Change mirror_hidden_paths in tools/publish-release.sh and the list together, reviewed." >&2
  return 1
}

# Prints the tree $tag in this checkout comes to once mirror_hidden_paths are
# dropped, the tree the mirror's copy of such a tag holds. Built in a scratch
# index, so the checkout's own index and work tree are not touched.
mirrored_tree() {
  local index="$work/mirror-index" left
  GIT_INDEX_FILE="$index" git read-tree "refs/tags/$tag^{tree}" || return 1
  GIT_INDEX_FILE="$index" GIT_LITERAL_PATHSPECS=1 \
    git rm -r -q -f --cached --ignore-unmatch -- "${mirror_hidden_paths[@]}" > /dev/null || return 1
  # git rm skips paths outside a sparse checkout without a word, which would
  # leave them in and make the whole tree look like the filtered one.
  left="$(GIT_INDEX_FILE="$index" GIT_LITERAL_PATHSPECS=1 git ls-files -- "${mirror_hidden_paths[@]}")" || return 1
  [ -z "$left" ] || {
    echo "the scratch index for $tag still holds paths the mirror drops (is this checkout sparse?):" >&2
    printf '%s\n' "$left" | head -n 5 | sed 's/^/  /' >&2
    return 1
  }
  GIT_INDEX_FILE="$index" git write-tree
}

# Stops unless the commit $1 on $repo carries the same source as $tag in this
# checkout. The mirror rewrites authorship, so the commits differ and only the
# trees are compared. A tag that carries $hidden_paths_file is mirrored without
# mirror_hidden_paths, so only $tag's tree minus those paths is accepted, and
# the whole tree means the mirror published them. A tag without the list was
# mirrored before it existed and holds $tag's tree whole. A tag moved to other
# source on the mirror shows up here.
check_source() {
  local commit="$1" remote_tree local_tree expected_tree
  local_tree="$(git rev-parse --verify --quiet "refs/tags/$tag^{tree}")" || {
    echo "$tag is not a tag in this checkout; run this from the checkout the release was tagged in" >&2
    return 1
  }
  expected_tree="$local_tree"
  if tag_hides_paths; then
    check_hidden_list || return 1
    expected_tree="$(mirrored_tree)" || return 1
  fi
  remote_tree="$(gh api "repos/$repo/git/commits/$commit" --jq .tree.sha)" || return 1
  [ "$remote_tree" = "$expected_tree" ] && return 0
  echo "$tag on $repo (commit $commit) holds tree $remote_tree," >&2
  if [ "$expected_tree" = "$local_tree" ]; then
    echo "but $tag here holds tree $local_tree:" >&2
  elif [ "$remote_tree" = "$local_tree" ]; then
    echo "which is $tag here whole, with ${mirror_hidden_paths[*]}: the mirror published" >&2
    echo "the paths it should drop, and $tag here without them holds tree $expected_tree." >&2
  else
    echo "but $tag here holds tree $expected_tree without ${mirror_hidden_paths[*]}," >&2
    echo "and tree $local_tree with them:" >&2
  fi
  echo "the release was not built from this source." >&2
  return 1
}

# Stops unless the BUILD-INFO that tools/build-apk.sh keeps beside the APK
# ($1) says it was built from $tag itself, from the commit $tag points at in
# this checkout, carries $tag's version, and records the digest of the very
# APK about to be signed. The package is built on another machine now, so
# that record is all that tells it apart from an older build still lying
# here, one of another commit, or one by commit, which skips the checks
# build-apk.sh makes on a tag.
check_build_info() {
  local info="$1" tag_commit built_ref built_commit built_version built_sum held
  local again="build it again with tools/build-apk.sh build $tag $repo, then run this again."
  [ -f "$info" ] || {
    echo "no BUILD-INFO beside $unsigned, so nothing says what it was built from." >&2
    echo "build it with tools/build-apk.sh build $tag $repo, then run this again." >&2
    return 1
  }
  tag_commit="$(git rev-parse --verify --quiet "refs/tags/$tag^{commit}")" || {
    echo "$tag is not a tag in this checkout; run this from the checkout the release was tagged in" >&2
    return 1
  }
  built_ref="$(sed -n 's/^ref=//p' "$info")"
  built_commit="$(sed -n 's/^commit=//p' "$info")"
  built_version="$(sed -n 's/^version=//p' "$info")"
  built_sum="$(sed -n 's/^apk-sha256=//p' "$info")"
  [ "$built_ref" = "$tag" ] || {
    echo "the APK was built from ${built_ref:-an unknown ref}, not from the tag $tag;" >&2
    echo "a build by commit skips the checks build-apk.sh makes on a tag." >&2
    echo "$again" >&2
    return 1
  }
  [ "$built_commit" = "$tag_commit" ] || {
    echo "the APK was built from ${built_commit:-an unknown commit}, but $tag is $tag_commit." >&2
    echo "$again" >&2
    return 1
  }
  [ "$built_version" = "$version" ] || {
    echo "the APK was built as version ${built_version:-unknown}, not $version." >&2
    echo "$again" >&2
    return 1
  }
  held="$(shasum -a 256 "$unsigned")"
  held="${held%% *}"
  [ "$built_sum" = "$held" ] || {
    echo "$unsigned comes to $held, but its BUILD-INFO records ${built_sum:-no digest}:" >&2
    echo "the two are not from the same build." >&2
    echo "$again" >&2
    return 1
  }
}

# Succeeds if $tag predates the release workflow attesting its files, judged
# by the workflow in the tag itself. git grep rather than `git show | grep -q`,
# which can lose git to a SIGPIPE and so fail under pipefail.
predates_attestation() {
  ! git grep -q attest-build-provenance "refs/tags/$tag" -- .github/workflows/release.yml
}

# Explains a failed `gh attestation verify` of $1, whose stderr is in $2. Only
# a missing attestation on a tag from before attestations may point at the
# opt-out; anything else (network, login, rate limit, a signer, ref or commit
# that does not match) must not, because that is what the check is for.
explain_unverified() {
  local name="$1" err="$2" workflow="$3"
  cat "$err" >&2
  # gh reports a missing attestation either as a 404 from the attestations
  # endpoint or, when the API answers with an empty list, in its own words:
  # "No attestations found for subject" on a terminal, and the returned
  # "no attestations found" error either way.
  if grep -qi 'no attestations found' "$err" \
    || { grep -q 'HTTP 404' "$err" && grep -q '/attestations/' "$err"; }; then
    echo "$name has no attestation that $workflow built it from $tag." >&2
    if predates_attestation; then
      echo "$tag was released before that workflow attested its files; to sign it" >&2
      echo "without the check, run this again with TSUBURU_ALLOW_UNATTESTED=$tag." >&2
    else
      echo "$tag was built by a workflow that attests, so this file should carry one." >&2
      echo "Do not sign; look at what the release holds and at its Release run." >&2
    fi
    return
  fi
  echo "could not verify that $workflow built $name from $tag (gh's reason is above)." >&2
  echo "Do not sign; try again later, or find out why if it keeps failing." >&2
}

# Checks every file SHA256SUMS (file $1, already through merge_sums) lists,
# apart from the Android package, by downloading it into $2 from the release
# of $tag on $repo: it has to come to the digest the list gives, and GitHub has
# to hold an attestation that $repo's release workflow built it from commit $3
# and $tag on one of GitHub's own runners. Taken from the list rather than from
# the release's file listing, so it also holds when this is run again over a
# list it signed before. A last line without a newline is read too, and the
# count is compared with awk's, because awk (merge_sums) passes such a line
# into what is signed.
check_provenance() {
  local sums="$1" dir="$2" commit="$3" line digest name held listed checked=0
  local workflow="$repo/.github/workflows/release.yml"
  while IFS= read -r line || [ -n "$line" ]; do
    digest="${line:0:64}"
    name="${line:66}"
    case "$name" in *.apk) continue ;; esac
    gh release download "$tag" --repo "$repo" -p "$name" -D "$dir"
    held="$(shasum -a 256 "$dir/$name")"
    held="${held%% *}"
    [ "$held" = "$digest" ] || {
      echo "$name on the release comes to $held, not the $digest SHA256SUMS lists" >&2
      return 1
    }
    gh attestation verify "$dir/$name" --repo "$repo" \
      --signer-workflow "$workflow" --source-ref "refs/tags/$tag" \
      --source-digest "$commit" --deny-self-hosted-runners \
      > /dev/null 2> "$dir/verify.err" || {
      explain_unverified "$name" "$dir/verify.err" "$workflow"
      return 1
    }
    rm -f "$dir/$name"
    checked=$((checked + 1))
  done < "$sums"
  listed="$(awk '$0 !~ /\.apk$/ { n++ } END { print n + 0 }' "$sums")"
  [ "$checked" -eq "$listed" ] || {
    echo "checked $checked files but SHA256SUMS lists $listed apart from the Android package" >&2
    return 1
  }
}

# Printed at the start and as the very last line when the attestation check is
# skipped, so it cannot scroll away under the signing output.
unattested_notice() {
  {
    echo
    echo "!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!"
    echo "!! TSUBURU_ALLOW_UNATTESTED=$tag"
    echo "!! $tag is signed WITHOUT checking that its files were built by the"
    echo "!! release workflow. Only for a tag released before attestations."
    echo "!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!"
  } >&2
}

# Sourced, this only defines the functions above, for the dry runs in
# tools/testdata and the Mirror workflow's list check.
if [ "${BASH_SOURCE[0]}" != "$0" ]; then
  echo "publish-release.sh was sourced: functions defined, nothing signed or published" >&2
  return 0
fi

tag="${1:?usage: publish-release.sh <tag> <owner/repo>}"
repo="${2:?usage: publish-release.sh <tag> <owner/repo>}"
version="${tag#v}"
keys="${TSUBURU_SIGNING_DIR:-$HOME/.tsuburu-signing}"
# A copy of this program refuses the corpus unless the `corpus` release
# carries a list of its shards signed with the release key, so nothing is
# published while that list is missing or does not verify. First, because
# nothing here depends on it and a missing list is fixed without a rebuild.
# TSUBURU_CORPUS_GATE makes it refuse the test key, so this checks with the
# app's key whatever the shell holds.
TSUBURU_CORPUS_GATE=1 "$(cd "$(dirname "$0")" && pwd)/sign-corpus.sh" verify "$repo" || {
  echo "the corpus check did not pass; see the lines above, fix that, then run this again." >&2
  exit 1
}
# apksigner and aapt2 are Java programs, so this needs the JDK as much as the
# build does.
# shellcheck source=tools/android-sdk.sh
. "$(cd "$(dirname "$0")" && pwd)/android-sdk.sh"
tools="$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)"
allow_unattested="${TSUBURU_ALLOW_UNATTESTED:-}"
if [ -n "$allow_unattested" ] && [ "$allow_unattested" != "$tag" ]; then
  echo "TSUBURU_ALLOW_UNATTESTED is $allow_unattested, not the $tag being published." >&2
  echo "It only skips the check for the one tag it names; unset it or set it to $tag." >&2
  exit 1
fi
umask 077
work="$(mktemp -d)"
if [ -n "$allow_unattested" ]; then
  unattested_notice
  trap 'rm -rf "$work"; unattested_notice' EXIT
else
  trap 'rm -rf "$work"' EXIT
fi

for needed in "$keys/tsuburu.jks" "$keys/password.txt" "$keys/releases.key"; do
  [ -r "$needed" ] || { echo "missing $needed" >&2; exit 1; }
done

# Before the slow checks below, so a forgotten Android build is said at once.
unsigned="$(find mobile/src-tauri/gen/android -name '*-unsigned.apk' -print -quit)"
[ -n "$unsigned" ] || { echo "no built APK; run the android build first" >&2; exit 1; }
check_build_info "$(dirname "$unsigned")/BUILD-INFO"

# --- that the release build made what the release holds ---
#
# Downloaded once, here, so the list signed at the end is the list checked.
gh release download "$tag" --repo "$repo" -p SHA256SUMS -D "$work"
# Only for its checks on the names: the Android line goes in further down.
merge_sums "$work/SHA256SUMS" "$version" "" > /dev/null
commit="$(release_commit)"
check_source "$commit"
if [ -n "$allow_unattested" ] && ! predates_attestation; then
  # Not under the notice: nothing is signed.
  trap 'rm -rf "$work"' EXIT
  echo "$tag was built by a release workflow that attests its files, so" >&2
  echo "TSUBURU_ALLOW_UNATTESTED is refused for it: it is only for tags released" >&2
  echo "before that. Unset it and find out why the check fails." >&2
  exit 1
fi
if [ -z "$allow_unattested" ]; then
  mkdir "$work/release"
  check_provenance "$work/SHA256SUMS" "$work/release" "$commit"
fi

# --- the Android package ---

apk="$work/tsuburu-$version.apk"
"$tools/zipalign" -p -f 4 "$unsigned" "$work/aligned.apk"
# `file:` rather than `pass:`: a password on a command line is visible to
# anyone who can run `ps` while this is signing, and to anything that traces
# the script. apksigner reads the two it wants from one stream in order, so
# the same password goes in twice.
pw="$work/pw"
printf '%s\n%s\n' "$(cat "$keys/password.txt")" "$(cat "$keys/password.txt")" > "$pw"
"$tools/apksigner" sign \
  --ks "$keys/tsuburu.jks" --ks-key-alias tsuburu \
  --ks-pass "file:$pw" --key-pass "file:$pw" \
  --out "$apk" "$work/aligned.apk"

# The version in the package, not the version in the name: they came apart
# once, and a rename made it look right.
# No `head` in the pipeline: it leaves early, the writer takes a SIGPIPE,
# and `pipefail` turns that into the whole script stopping here.
said="$("$tools/aapt2" dump badging "$apk" | sed -n "1s/.*versionName='\([^']*\)'.*/\1/p")"
[ "$said" = "$version" ] || { echo "the package says $said, not $version" >&2; exit 1; }

# Where it was published from is baked in at compile time, and a build that
# was not told has no way to ever update itself again. Every other platform
# is built by the workflow, which always sets it; this one is built by hand,
# where it is one forgotten variable away from shipping a dead end. v0.4.1
# went out like that.
unzip -p "$apk" 'lib/arm64-v8a/*.so' > "$work/lib.so"
grep -qa "$repo" "$work/lib.so" || {
  echo "the package does not know where it was published from." >&2
  echo "rebuild it with TSUBURU_RELEASES=$repo set, then run this again." >&2
  exit 1
}
# Absolute source paths are written into the binary, so a package built
# without `tools/build-apk.sh` carries the builder's home directory - account
# name and all - to everyone who installs it. v0.4.7 shipped with 53 of them.
if LC_ALL=C grep -qa -- "$HOME" "$work/lib.so"; then
  echo "the package was built with this machine's paths in it." >&2
  echo "build it with tools/build-apk.sh, then run this again." >&2
  exit 1
fi
# The interface is embedded as the binary compiles, from whatever `web/dist`
# held at the time, and a package carrying a months-old one is indistinguishable
# from a current one by its version: v0.4.9 through v0.6.2 all shipped the
# interface from v0.4.8, and the export button the readers were told about did
# nothing on a phone. The embedded names are the built file names, so they are
# in `web/dist` if and only if this package was built from it.
for asset in $(LC_ALL=C grep -Eao 'assets/index-[A-Za-z0-9_-]+\.(js|css)' "$work/lib.so" | sort -u); do
  [ -e "web/dist/$asset" ] || {
    echo "the package carries an interface that is not the built one ($asset)." >&2
    echo "build it with tools/build-apk.sh, then run this again." >&2
    exit 1
  }
done
"$tools/apksigner" verify "$apk"
gh release upload "$tag" "$apk" --repo "$repo" --clobber

# --- what the release says its files are, and that it is ours ---

cd "$work"
# The APK was added after the build wrote this, so its line goes in here.
# Taken on its own line: a failing substitution inside an argument would not
# stop the script, and the list would be signed without the APK.
apk_line="$(shasum -a 256 "tsuburu-$version.apk")"
merge_sums SHA256SUMS "$version" "$apk_line" > sums.new
LC_ALL=C sort -k2 sums.new > SHA256SUMS
rm -f sums.new

openssl pkeyutl -sign -inkey "$keys/releases.key" -rawin -in SHA256SUMS -out SHA256SUMS.sig
openssl pkeyutl -verify -pubin -inkey "$keys/releases.pub" -rawin -in SHA256SUMS -sigfile SHA256SUMS.sig

gh release upload "$tag" SHA256SUMS SHA256SUMS.sig --repo "$repo" --clobber

# --- that the release still holds what was just signed ---
#
# v0.4.6 went out with an APK nobody had signed over: a second workflow, in
# the repository this one mirrors from, finished after this script did and
# copied its own package across. GitHub reports each asset's digest, so the
# release can be asked what it is actually holding rather than trusted to
# still be holding it.
mismatch=
while read -r digest name; do
  held="$(gh api "repos/$repo/releases/tags/$tag" \
    --jq ".assets[] | select(.name == \"$name\") | .digest" | sed 's/^sha256://')"
  [ "$held" = "$digest" ] || { echo "$name on the release is $held, not $digest" >&2; mismatch=1; }
done < SHA256SUMS
[ -z "$mismatch" ] || {
  echo "the release does not hold what was signed; run this again once nothing else is writing to it" >&2
  exit 1
}

echo
echo "published tsuburu-$version.apk, and signed what the release says its files are"
