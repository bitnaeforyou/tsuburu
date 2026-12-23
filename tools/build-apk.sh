#!/usr/bin/env bash
# Builds the Android package on the build server, unsigned, and brings it back
# to where tools/publish-release.sh signs it. The key stays on this machine;
# the build, which is the slow part, does not have to.
#
#   tools/build-apk.sh build <tag-or-commit> <owner/repo>
#   tools/build-apk.sh fetch <tag-or-commit>
#
# `build` sends `git archive` of the commit to the server, builds it there in a
# limited container, waits, and places the APK, its BUILD-INFO and the web/dist
# it embeds. `fetch` picks up a build this machine stopped waiting for.
#
# The checksum re-checked here proves only that the file arrived as the server
# wrote it, not how it was built: the package trusts the build server's build
# environment, the caches it shares between builds included, as the desktop
# builds trust GitHub's.
#
# TSUBURU_BUILD_HOST is the server's ssh host and TSUBURU_BUILD_DIR the
# project folder there. Both are required and written down nowhere in here,
# because this repository is public.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
apk_dir="$here/mobile/src-tauri/gen/android"
apk_path="$apk_dir/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk"
apk_name="$(basename "$apk_path")"
poll_seconds=30
memory_limit=6g
memory_retry=8g
free_gib=6
retry_free_gib=10
# The container stops itself after 90 minutes and a minute's grace; past this
# something other than the build is wrong.
job_deadline_seconds=$((100 * 60))
image_deadline_seconds=$((60 * 60))
# A container that has not left `created` after this long never will.
created_deadline_seconds=$((3 * 60))
ssh_attempts=4
ssh_first_delay=10

usage() {
  echo "usage: build-apk.sh build <tag-or-commit> <owner/repo>" >&2
  echo "       build-apk.sh fetch <tag-or-commit>" >&2
  exit 1
}

die() {
  echo "$1" >&2
  exit 1
}

q() { printf '%q' "$1"; }

now() { date +%s; }

# One short call per question: the server drops connections that idle, and a
# held one would outlive this machine going to sleep.
remote() {
  ssh -o ConnectTimeout=15 -o BatchMode=yes -- "$host" "$1"
}

# For the calls a wait depends on: a dropped connection (ssh's 255) is tried
# again a few times, further apart each time, before giving up with 255.
remote_retry() {
  local attempt=1 delay="$ssh_first_delay" status
  while :; do
    status=0
    remote "$1" || status=$?
    [ "$status" -eq 255 ] || return "$status"
    [ "$attempt" -lt "$ssh_attempts" ] || return 255
    echo "lost the build server; trying again in ${delay}s" >&2
    sleep "$delay"
    attempt=$((attempt + 1))
    delay=$((delay * 2))
  done
}

lost_server() {
  die "lost the build server $1; what runs there keeps running. Run build-apk.sh fetch $ref once it answers again."
}

resolve_commit() {
  git -C "$here" rev-parse --verify --quiet "$ref^{commit}" || die "$ref is not a commit or tag in this checkout"
}

# A tag has to be the one that was pushed, not one moved here since, and has
# to carry its own version: publish-release.sh would refuse it anyway, an
# hour later.
check_tag() {
  local pushed version
  pushed="$(git -C "$here" ls-remote origin "refs/tags/$ref^{}")" || die "could not ask origin for $ref"
  pushed="${pushed%%[[:space:]]*}"
  [ "$pushed" = "$commit" ] || die "$ref here is $commit, but on origin it is ${pushed:-missing}; push the tag first"
  version="$(git -C "$here" show "$commit:mobile/src-tauri/tauri.conf.json" \
    | sed -n 's/^  "version": "\([^"]*\)",$/\1/p')"
  [ "$version" = "${ref#v}" ] || die "$ref holds version ${version:-none} in mobile/src-tauri/tauri.conf.json"
}

# The build tools come from this checkout, not from the tag, so for a release
# they have to be ones that are committed: BUILD-INFO names the checkout's
# commit, and that only says what built the package if nothing was changed.
check_tools_clean() {
  local dirty
  dirty="$(git -C "$here" status --porcelain -- tools/android-build tools/build-apk.sh)" || die "could not ask git about tools/"
  [ -z "$dirty" ] || die "tools/android-build or tools/build-apk.sh has uncommitted changes; commit them before building $ref:
$dirty"
}

is_count() {
  case "$1" in '' | *[!0-9]*) return 1 ;; esac
}

# Fails, saying why, unless the server has room, as its own rules ask: one
# job at a time, at least $1 GiB available, a root disk that is not filling up.
check_headroom() {
  local min_free="$1" report free root jobs
  report="$(remote "bash -o pipefail -c \"free -g | awk '/^Mem:/ { print \\\$7 }' && df --output=pcent / | tail -1 | tr -dc 0-9 && echo && docker ps --filter name=job- -q | wc -l\"")" || {
    echo "could not ask the build server for its headroom" >&2
    return 1
  }
  { read -r free; read -r root; read -r jobs; } <<< "$report" || true
  is_count "${free:-}" || { echo "the build server did not report its available memory" >&2; return 1; }
  is_count "${root:-}" || { echo "the build server did not report its root disk use" >&2; return 1; }
  is_count "${jobs:-}" || { echo "the build server did not report its running jobs" >&2; return 1; }
  [ "$jobs" -eq 0 ] || { echo "another job is running on the build server; try again when it is done" >&2; return 1; }
  [ "$free" -ge "$min_free" ] || { echo "the build server has ${free} GiB available, under $min_free" >&2; return 1; }
  [ "$root" -lt 80 ] || { echo "the build server's root disk is ${root}% full" >&2; return 1; }
}

ship_archive() {
  local d
  d="$(q "$dir/$commit")"
  remote "rm -rf $d/src && mkdir -p $d/src"
  git -C "$here" archive --format=tar "$commit" | remote "tar -x -C $d/src"
}

ship_source() {
  local d c
  d="$(q "$dir/$commit")"
  c="$(q "$dir/cache")"
  remote "rm -rf $d && mkdir -p $d/out $d/tools $c/cargo-registry $c/cargo-git $c/gradle $c/npm $c/home"
  ship_archive
  # From this checkout, not from the commit: older tags have no build image.
  COPYFILE_DISABLE=1 tar --no-xattrs -C "$here/tools/android-build" -cf - Dockerfile build-in-container.sh | remote "tar -x -C $d/tools"
}

# The image is named after its Dockerfile, so an unchanged one is reused and
# any change makes a new one. Built in the background and polled, like the
# job, from a folder of its own: a run stopped while it builds leaves it
# building, and the next run waits for that build instead of starting another.
ensure_image() {
  local b present started status deadline
  b="$(q "$dir/image-build/${image#*:}")"
  present="$(remote "if docker image inspect $(q "$image") > /dev/null 2>&1; then echo yes; else echo no; fi")" \
    || die "could not ask the build server for $image"
  if [ "$present" = yes ]; then
    # What an earlier, failed build of this image left there is moot now.
    remote "rm -rf $b" || echo "could not remove $dir/image-build/${image#*:} on the build server" >&2
    return 0
  fi
  started="$(remote "mkdir -p $b && if [ -f $b/pid ] && [ ! -f $b/status ] && kill -0 \"\$(cat $b/pid)\" 2> /dev/null; then echo waiting; else rm -f $b/status $b/pid && cp $(q "$dir/$commit")/tools/Dockerfile $b/Dockerfile && { nohup sh -c 'docker build -t $(q "$image") - < $b/Dockerfile > $b/image.log 2>&1; echo \$? > $b/status' > /dev/null 2>&1 & echo \$! > $b/pid; } && echo started; fi")" \
    || die "could not start building $image on the build server"
  if [ "$started" = waiting ]; then
    echo "waiting for the build of $image an earlier run started on the build server"
  else
    echo "building $image on the build server (once per Dockerfile)"
  fi
  deadline=$(($(now) + image_deadline_seconds))
  while :; do
    sleep "$poll_seconds"
    status="$(remote_retry "cat $b/status 2> /dev/null || true")" || lost_server "while it built $image"
    [ -z "$status" ] || break
    [ "$(now)" -lt "$deadline" ] || die "$image is still building after $((image_deadline_seconds / 60)) minutes; its log is $dir/image-build/${image#*:}/image.log on the build server"
  done
  [ "$status" = 0 ] || {
    remote "tail -50 $b/image.log" >&2 || true
    die "building the image failed; its log stays in $dir/image-build/${image#*:} on the build server"
  }
  remote "rm -rf $b" || echo "could not remove the image build's folder on the build server" >&2
}

# What the job is run with, kept on the server beside the source, so that
# `fetch` can start the job again with the same values after this machine
# has gone.
write_request() {
  local image_id script_sum
  image_id="$(remote "docker image inspect -f '{{.Id}}' $(q "$image")")" || die "could not ask the build server for the ID of $image"
  [[ "$image_id" =~ ^sha256:[0-9a-f]{64}$ ]] || die "the build server gave $image the ID '$image_id'"
  script_sum="$(shasum -a 256 "$here/tools/build-apk.sh")"
  printf '%s\n' \
    "TSUBURU_RELEASES=$repo" \
    "BUILD_COMMIT=$commit" \
    "BUILD_REF=$ref" \
    "BUILD_IMAGE=$image" \
    "BUILD_IMAGE_ID=$image_id" \
    "BUILD_CHECKOUT=$(git -C "$here" rev-parse HEAD)" \
    "BUILD_SCRIPT_SHA256=${script_sum%% *}" \
    | remote "cat > $(q "$dir/$commit")/request.env" || die "could not write the build's request on the build server"
}

# Runs the job from the image ID in request.env, so it is the image that was
# checked, not whatever the tag names by now.
start_job() {
  local memory="$1" d c status=0
  d="$(q "$dir/$commit")"
  c="$(q "$dir/cache")"
  remote "rm -rf $d/out && mkdir -p $d/out && docker run -d --init --name $(q "$job") \
    --memory $memory --memory-swap $memory --cpus 8 \
    --user \"\$(id -u):\$(id -g)\" \
    --env-file $d/request.env \
    -e HOME=/cache/home -e GRADLE_USER_HOME=/cache/gradle -e npm_config_cache=/cache/npm \
    -v $d/src:/tsuburu -v $d/out:/out -v $d/tools:/tools:ro -v $c:/cache \
    -v $c/cargo-registry:/cargo/registry -v $c/cargo-git:/cargo/git \
    \"\$(sed -n 's/^BUILD_IMAGE_ID=//p' $d/request.env)\" /tools/build-in-container.sh > /dev/null" || status=$?
  if [ "$status" -eq 255 ]; then
    # Whether the job started is unknown, so its folder stays.
    phase=started
    lost_server "while it started $job"
  fi
  if [ "$status" -ne 0 ]; then
    remote "docker rm -f $(q "$job") > /dev/null 2>&1 || true" || true
    die "could not start $job on the build server; nothing of it is left running"
  fi
  phase=started
  echo "started $job on the build server"
}

# Prints "<exit code> <oom killed>" once the job has stopped, or one of
# missing, stuck, timeout, lost or error.
wait_job() {
  local state status deadline created_since=''
  deadline=$(($(now) + job_deadline_seconds))
  while :; do
    status=0
    state="$(remote_retry "if docker container inspect $(q "$job") > /dev/null 2>&1; then docker container inspect -f '{{.State.Status}} {{.State.ExitCode}} {{.State.OOMKilled}}' $(q "$job"); else echo missing; fi")" || status=$?
    case "$status" in
      0) ;;
      255) echo lost; return ;;
      *) echo error; return ;;
    esac
    case "$state" in
      missing) echo missing; return ;;
      exited\ * | dead\ *) printf '%s\n' "${state#* }"; return ;;
      'created 0 '*)
        created_since="${created_since:-$(now)}"
        [ $(($(now) - created_since)) -lt "$created_deadline_seconds" ] || { echo stuck; return; }
        ;;
      created\ *) printf '%s\n' "${state#* }"; return ;;
      running\ * | restarting\ * | paused\ * | removing\ *) created_since='' ;;
      *) echo error; return ;;
    esac
    [ "$(now)" -lt "$deadline" ] || { echo timeout; return; }
    sleep "$poll_seconds"
  done
}

fail_job() {
  local d
  d="$(q "$dir/$commit")"
  remote "tail -50 $d/out/build.log" >&2 || true
  remote "docker rm -f $(q "$job") > /dev/null; rm -rf $d/src $d/tools" || true
  die "the build failed; its log stays on the build server until the next build of $commit"
}

# Starts the job once more with more memory, from a fresh copy of the source:
# the first try may have left it changed, the lockfile among it, and the check
# on that has to see the tagged one.
retry_job() {
  echo "the build ran out of memory; trying once more with $memory_retry" >&2
  remote "docker rm $(q "$job") > /dev/null" || die "could not remove the stopped $job on the build server"
  check_headroom "$retry_free_gib" || fail_job
  phase=shipped
  ship_archive
  start_job "$memory_retry"
}

# Waits for the job, retrying once with more memory if the kernel killed it
# for lack of it and the server has that much to spare.
finish_job() {
  local result code oom retried=''
  while :; do
    result="$(wait_job)"
    case "$result" in
      missing) return 0 ;;
      lost) lost_server "while it waited for $job" ;;
      error) die "could not tell what state $job is in on the build server; run build-apk.sh fetch $ref to look again" ;;
      timeout) die "$job is still running after $((job_deadline_seconds / 60)) minutes; look at it on the build server, or run build-apk.sh fetch $ref later" ;;
      stuck)
        remote "docker rm -f $(q "$job") > /dev/null; rm -rf $(q "$dir/$commit")" || true
        phase=''
        die "$job never left 'created'; it was removed"
        ;;
    esac
    code="${result%% *}"
    oom="${result#* }"
    if [ "$code" -ne 0 ] && [ "$oom" = true ] && [ -z "$retried" ]; then
      retried=1
      retry_job
      continue
    fi
    [ "$code" -eq 0 ] || fail_job
    remote "docker rm $(q "$job") > /dev/null" || echo "could not remove $job on the build server" >&2
    return 0
  done
}

# Takes the build into $stage and checks it before anything here changes:
# exactly the files the container writes, all plain files, each listed one
# checked against its sum.
fetch_output() {
  local d has listed present built_commit
  d="$(q "$dir/$commit")"
  has="$(remote_retry "if test -f $d/out/SHA256SUMS; then echo yes; else echo no; fi")" || lost_server "while it looked for the build of $commit"
  [ "$has" = yes ] || die "no finished build of $commit on the build server; run build-apk.sh build"
  # -r without -l: a link on the server is skipped, not copied, and then
  # missing from the list below.
  rsync -rt -e "ssh -o ConnectTimeout=15 -o BatchMode=yes" "$host:$(q "$dir/$commit/out/")" "$stage/out/" \
    || die "could not copy the build of $commit from the build server; run build-apk.sh fetch $ref"
  present="$(cd "$stage/out" && find . -mindepth 1 -type f | sed 's|^\./||' | LC_ALL=C sort | tr '\n' ' ')"
  [ "$present" = "BUILD-INFO SHA256SUMS $apk_name build.log web-dist.tar " ] \
    && [ -z "$(find "$stage/out" -mindepth 1 ! -type f)" ] \
    || die "the build on the server holds other files than it should: $(cd "$stage/out" && find . -mindepth 1 | sed 's|^\./||' | LC_ALL=C sort | tr '\n' ' ')"
  grep -Evq '^[0-9a-f]{64}  [^ ]+$' "$stage/out/SHA256SUMS" && die "SHA256SUMS of the build has a malformed line"
  listed="$(awk '{ print $2 }' "$stage/out/SHA256SUMS" | LC_ALL=C sort | tr '\n' ' ')"
  [ "$listed" = "BUILD-INFO $apk_name web-dist.tar " ] || die "SHA256SUMS of the build lists ${listed:-nothing}, not BUILD-INFO, the APK and web-dist.tar"
  (cd "$stage/out" && shasum -a 256 -c SHA256SUMS) || die "the build of $commit did not arrive as the server wrote it"
  built_commit="$(sed -n 's/^commit=//p' "$stage/out/BUILD-INFO")"
  [ "$built_commit" = "$commit" ] || die "the build on the server is of ${built_commit:-an unknown commit}, not $commit"
}

# Writes the checked APK's digest into its BUILD-INFO, so publish-release.sh
# signs only the very bytes this record describes: the commit and version in
# it say nothing about which file lies beside it.
record_apk_digest() {
  local info="$stage/out/BUILD-INFO" apk_sum
  grep -q '^apk-sha256=' "$info" && die "BUILD-INFO of the build already records an APK digest; it was not written by build-in-container.sh"
  apk_sum="$(shasum -a 256 "$stage/out/$apk_name")"
  echo "apk-sha256=${apk_sum%% *}" >> "$info"
}

# The server's own names must not travel to everyone who installs the
# package; the container cannot see them, so only this side can look.
check_leaks() {
  unzip -p "$stage/out/$apk_name" 'lib/arm64-v8a/*.so' > "$stage/lib.so" || die "could not read the binary in the APK"
  [ -s "$stage/lib.so" ] || die "the APK holds no lib/arm64-v8a binary"
  if LC_ALL=C grep -aqF -e "$dir" -e "$host" "$stage/lib.so"; then
    die "the binary carries TSUBURU_BUILD_DIR or TSUBURU_BUILD_HOST; it is not placed"
  fi
}

# Unpacked into the stage first, so a bad archive leaves web/dist as it was.
unpack_web() {
  local entries names
  entries="$(tar -tvf "$stage/out/web-dist.tar")" || die "could not read web-dist.tar"
  names="$(tar -tf "$stage/out/web-dist.tar")" || die "could not read web-dist.tar"
  if grep -Evq '^[-d]' <<< "$entries"; then
    die "web-dist.tar holds something other than files and folders"
  fi
  if grep -Eq '(^/|(^|/)\.\.(/|$))' <<< "$names"; then
    die "web-dist.tar holds a path outside web/dist"
  fi
  mkdir "$stage/dist"
  tar -x -C "$stage/dist" -f "$stage/out/web-dist.tar"
}

# Exactly where publish-release.sh looks. It takes the first *-unsigned.apk it
# finds, so every other one goes first; it checks the interface the binary
# embeds against web/dist, so that is the one from the same build; and it
# checks BUILD-INFO beside the APK against the tag it publishes.
place_output() {
  mkdir -p "$(dirname "$apk_path")"
  find "$apk_dir" \( -name '*-unsigned.apk' -o -name BUILD-INFO \) -delete
  # The record goes in before the package it describes: a run stopped part
  # way leaves a BUILD-INFO with no APK, which publish-release.sh refuses,
  # and never an APK beside an older BUILD-INFO.
  mv "$stage/out/BUILD-INFO" "$(dirname "$apk_path")/BUILD-INFO"
  if [ -e "$here/web/dist" ]; then
    mv "$here/web/dist" "$stage/old-dist"
  fi
  mv "$stage/dist" "$here/web/dist"
  mv "$stage/out/$apk_name" "$apk_path"
  cat "$(dirname "$apk_path")/BUILD-INFO"
  shasum -a 256 "$apk_path"
}

# Keeps the caches and the image this package was built with, nothing else.
clean_server() {
  local built_image
  built_image="$(sed -n 's/^image=//p' "$(dirname "$apk_path")/BUILD-INFO")"
  [[ "$built_image" =~ ^tsuburu-android-build:[0-9a-f]{12}$ ]] || {
    echo "BUILD-INFO names the image '$built_image'; no image was removed on the build server" >&2
    remote "rm -rf $(q "$dir/$commit")" || echo "could not remove $dir/$commit on the build server" >&2
    return
  }
  remote "rm -rf $(q "$dir/$commit") && docker image ls --format '{{.Repository}}:{{.Tag}}' tsuburu-android-build | { grep -vxF $(q "$built_image") || true; } | xargs -r docker image rm > /dev/null" || {
    echo "could not clean up on the build server; the package here is fine" >&2
  }
}

# A run that stops after the source went over and before the job started
# takes the source away again, and the job too in case it was stopped inside
# `docker run`; a started job is left for `fetch`. Removing the job is safe
# here: none of this name existed when this run began.
on_exit() {
  rm -rf "$stage"
  if [ "$phase" = shipped ]; then
    remote "docker rm -f $(q "$job") > /dev/null 2>&1; rm -rf $(q "$dir/$commit")" || echo "could not remove $job and $dir/$commit on the build server" >&2
  fi
}

# When a tag moved, the builds of the commit it named before are of no use:
# publish-release.sh refuses them. Removes each finished one, its container
# and its folder, found by the tag its request.env recorded; a running one
# is left alone. Run on the server with the folder, the tag and the commit
# being built as arguments.
read -r -d '' drop_moved_tag_script << 'EOF' || true
set -u
dir="$1" ref="$2" keep="$3"
for request in "$dir"/*/request.env; do
  [ -f "$request" ] || continue
  folder="${request%/request.env}"
  commit="${folder##*/}"
  [[ "$commit" =~ ^[0-9a-f]{40}$ ]] && [ "$commit" != "$keep" ] || continue
  grep -qxF "BUILD_REF=$ref" "$request" || continue
  job="job-tsuburu-apk-${commit:0:12}"
  state="$(docker container inspect -f '{{.State.Status}}' "$job" 2> /dev/null || echo missing)"
  case "$state" in
    exited | dead) docker rm "$job" > /dev/null || continue ;;
    missing) ;;
    *) echo "left $job, which is $state" >&2; continue ;;
  esac
  rm -rf "$folder"
  echo "removed the build of $commit, which $ref named before"
done
EOF

drop_moved_tag_builds() {
  remote "bash -s -- $(q "$dir") $(q "$ref") $(q "$commit")" <<< "$drop_moved_tag_script" \
    || echo "could not look for older builds of $ref on the build server" >&2
}

command="${1:-}"
ref="${2:-}"
[ -n "$ref" ] || usage
case "$command" in
  build)
    repo="${3:-}"
    [ -n "$repo" ] || usage
    [[ "$repo" =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]] || die "$repo is not owner/repo"
    ;;
  fetch) ;;
  *) usage ;;
esac
host="${TSUBURU_BUILD_HOST:?set TSUBURU_BUILD_HOST to the ssh host of the build server}"
dir="${TSUBURU_BUILD_DIR:?set TSUBURU_BUILD_DIR to the tsuburu project folder on the build server}"
case "$host" in
  -* | *[[:space:]]*) die "TSUBURU_BUILD_HOST must be an ssh host name" ;;
esac
case "$dir" in
  /*) ;;
  *) die "TSUBURU_BUILD_DIR must be an absolute path" ;;
esac
case "$dir" in
  *'~'* | *[[:space:]]*) die "TSUBURU_BUILD_DIR must hold no ~ and no spaces" ;;
esac
dir="${dir%/}"

commit="$(resolve_commit)"
job="job-tsuburu-apk-${commit:0:12}"

umask 077
stage="$(mktemp -d)"
phase=''
trap on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [ "$command" = build ]; then
  dockerfile_sum="$(shasum -a 256 "$here/tools/android-build/Dockerfile")"
  image="tsuburu-android-build:${dockerfile_sum:0:12}"
  case "$ref" in
    v*)
      check_tag
      check_tools_clean
      ;;
  esac
  existing="$(remote "docker ps -aq --filter name=^$(q "$job")\$")" || die "could not ask the build server whether $job exists"
  [ -z "$existing" ] || die "$job already exists on the build server; use build-apk.sh fetch $ref"
  case "$ref" in v*) drop_moved_tag_builds ;; esac
  check_headroom "$free_gib" || exit 1
  phase=shipped
  ship_source
  ensure_image
  write_request
  check_headroom "$free_gib" || exit 1
  start_job "$memory_limit"
fi

finish_job
fetch_output
record_apk_digest
check_leaks
unpack_web
place_output
clean_server
