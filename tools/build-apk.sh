#!/usr/bin/env bash
# Builds the Android package on the build server, unsigned, and brings it back
# to where tools/publish-release.sh signs it. The key stays on this machine;
# the build, which is the slow part, does not have to.
#
#   tools/build-apk.sh build <tag-or-commit> <owner/repo>
#   tools/build-apk.sh fetch <tag-or-commit>
#
# `build` sends `git archive` of the commit to the server, builds it there in a
# limited container, waits, and places the APK and the web/dist it embeds.
# `fetch` picks up a build this machine stopped waiting for.
#
# The checksum re-checked here proves only that the file arrived as the server
# wrote it, not how it was built: the package trusts the build server's build
# environment, as the desktop builds trust GitHub's.
#
# TSUBURU_BUILD_HOST is the server's ssh host and TSUBURU_BUILD_DIR the
# project folder there. Both are required and written down nowhere in here,
# because this repository is public.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
apk_dir="$here/mobile/src-tauri/gen/android"
apk_path="$apk_dir/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk"
poll_seconds=30
memory_limit=6g
memory_retry=8g
retry_free_gib=10

usage() {
  echo "usage: build-apk.sh build <tag-or-commit> <owner/repo>" >&2
  echo "       build-apk.sh fetch <tag-or-commit>" >&2
  exit 1
}

q() { printf '%q' "$1"; }

# One short call per question: the server drops connections that idle, and a
# held one would outlive this machine going to sleep.
remote() {
  ssh -o ConnectTimeout=15 -o BatchMode=yes "$host" "$1"
}

resolve_commit() {
  git -C "$here" rev-parse --verify --quiet "$ref^{commit}" || {
    echo "$ref is not a commit or tag in this checkout" >&2
    exit 1
  }
}

# A tag has to be the one that was pushed, not one moved here since, and has
# to carry its own version: publish-release.sh would refuse it anyway, an
# hour later.
check_tag() {
  case "$ref" in v*) ;; *) return ;; esac
  local pushed version
  pushed="$(git -C "$here" ls-remote origin "refs/tags/$ref^{}")" || {
    echo "could not ask origin for $ref" >&2
    exit 1
  }
  pushed="${pushed%%[[:space:]]*}"
  [ "$pushed" = "$commit" ] || {
    echo "$ref here is $commit, but on origin it is ${pushed:-missing}; push the tag first" >&2
    exit 1
  }
  version="$(git -C "$here" show "$commit:mobile/src-tauri/tauri.conf.json" \
    | sed -n 's/^  "version": "\([^"]*\)",$/\1/p')"
  [ "$version" = "${ref#v}" ] || {
    echo "$ref holds version ${version:-none} in mobile/src-tauri/tauri.conf.json" >&2
    exit 1
  }
}

# Stops unless the server has room, as its own rules ask: one job at a time,
# enough memory, a root disk that is not filling up.
check_headroom() {
  local report
  report="$(remote "free -g | awk '/^Mem:/ { print \$7 }'; df --output=pcent / | tail -1 | tr -dc 0-9; echo; docker ps --filter name=job- -q | wc -l")"
  local free root jobs
  { read -r free; read -r root; read -r jobs; } <<< "$report"
  [ "$jobs" -eq 0 ] || { echo "another job is running on the build server; try again when it is done" >&2; exit 1; }
  [ "$free" -ge 6 ] || { echo "the build server has ${free} GiB available, under 6" >&2; exit 1; }
  [ "$root" -lt 80 ] || { echo "the build server's root disk is ${root}% full" >&2; exit 1; }
}

ship_source() {
  local d
  d="$(q "$dir/$commit")"
  remote "rm -rf $d && mkdir -p $d/src $d/out $d/tools $(q "$dir")/cache/cargo-registry $(q "$dir")/cache/cargo-git $(q "$dir")/cache/gradle $(q "$dir")/cache/npm $(q "$dir")/cache/home"
  git -C "$here" archive --format=tar "$commit" | remote "tar -x -C $d/src"
  # From this checkout, not from the commit: older tags have no build image.
  COPYFILE_DISABLE=1 tar --no-xattrs -C "$here/tools/android-build" -cf - Dockerfile build-in-container.sh | remote "tar -x -C $d/tools"
}

# The image is named after its Dockerfile, so an unchanged one is reused and
# any change makes a new one. Built in the background and polled, like the job.
ensure_image() {
  local d status
  d="$(q "$dir/$commit")"
  if remote "docker image inspect $(q "$image") > /dev/null 2>&1"; then
    return
  fi
  echo "building $image on the build server (once per Dockerfile)"
  remote "cd $d && nohup sh -c 'docker build -t $(q "$image") tools > image.log 2>&1; echo \$? > image.status' > /dev/null 2>&1 &"
  while :; do
    sleep "$poll_seconds"
    status="$(remote "cat $d/image.status 2>/dev/null || true")"
    [ -z "$status" ] || break
  done
  [ "$status" = 0 ] || {
    remote "tail -50 $d/image.log" >&2 || true
    echo "building the image failed" >&2
    exit 1
  }
}

start_job() {
  local memory="$1" d c
  d="$(q "$dir/$commit")"
  c="$(q "$dir")/cache"
  remote "rm -rf $d/out && mkdir -p $d/out && docker run -d --name $(q "$job") \
    --memory $memory --memory-swap $memory --cpus 8 \
    --user \"\$(id -u):\$(id -g)\" \
    -e TSUBURU_RELEASES=$(q "$repo") -e BUILD_COMMIT=$(q "$commit") \
    -e BUILD_REF=$(q "$ref") -e BUILD_IMAGE=$(q "$image") \
    -e HOME=/cache/home -e GRADLE_USER_HOME=/cache/gradle -e npm_config_cache=/cache/npm \
    -v $d/src:/tsuburu -v $d/out:/out -v $d/tools:/tools:ro -v $c:/cache \
    -v $c/cargo-registry:/cargo/registry -v $c/cargo-git:/cargo/git \
    $(q "$image") /tools/build-in-container.sh > /dev/null"
  echo "started $job on the build server"
}

# Prints "<exit code> <oom killed>" once the job has stopped, or nothing if
# there is no such container.
wait_job() {
  local state
  while :; do
    state="$(remote "docker inspect -f '{{.State.Status}} {{.State.ExitCode}} {{.State.OOMKilled}}' $(q "$job") 2>/dev/null || true")"
    case "$state" in
      '') return ;;
      exited*|dead*) printf '%s\n' "${state#* }"; return ;;
    esac
    sleep "$poll_seconds"
  done
}

fail_job() {
  local d
  d="$(q "$dir/$commit")"
  remote "tail -50 $d/out/build.log" >&2 || true
  remote "docker rm $(q "$job") > /dev/null; rm -rf $d/src $d/tools" || true
  echo "the build failed; its log stays on the build server until the next build of $commit" >&2
  exit 1
}

# Waits for the job, retrying once with more memory if it was killed for
# lack of it and the server has that much to spare.
finish_job() {
  local result code oom free
  result="$(wait_job)"
  [ -n "$result" ] || return 0
  code="${result%% *}"
  oom="${result#* }"
  if [ "$code" -ne 0 ] && { [ "$oom" = true ] || [ "$code" -eq 137 ]; } && [ "${retried:-}" != 1 ]; then
    free="$(remote "free -g | awk '/^Mem:/ { print \$7 }'")"
    if [ "$free" -ge "$retry_free_gib" ]; then
      echo "the build ran out of memory; trying once more with $memory_retry" >&2
      remote "docker rm $(q "$job") > /dev/null"
      retried=1
      start_job "$memory_retry"
      finish_job
      return
    fi
  fi
  [ "$code" -eq 0 ] || fail_job
  remote "docker rm $(q "$job") > /dev/null"
}

fetch_output() {
  local d
  d="$(q "$dir/$commit")"
  remote "test -f $d/out/SHA256SUMS" || {
    echo "no finished build of $commit on the build server; run build-apk.sh build" >&2
    exit 1
  }
  rsync -a -e "ssh -o ConnectTimeout=15 -o BatchMode=yes" "$host:$dir/$commit/out/" "$stage/"
  (cd "$stage" && shasum -a 256 -c SHA256SUMS)
  local built_commit
  built_commit="$(sed -n 's/^commit=//p' "$stage/BUILD-INFO")"
  [ "$built_commit" = "$commit" ] || {
    echo "the build on the server is of ${built_commit:-an unknown commit}, not $commit" >&2
    exit 1
  }
}

# Exactly where publish-release.sh looks. It takes the first *-unsigned.apk it
# finds, so every other one goes first; and it checks the interface the
# binary embeds against web/dist, so that is the one from the same build.
place_output() {
  find "$apk_dir" -name '*-unsigned.apk' -delete
  mkdir -p "$(dirname "$apk_path")"
  mv "$stage/app-universal-release-unsigned.apk" "$apk_path"
  rm -rf "$here/web/dist"
  mkdir "$here/web/dist"
  tar -x -C "$here/web/dist" -f "$stage/web-dist.tar"
  cat "$stage/BUILD-INFO"
  shasum -a 256 "$apk_path"
}

# Keeps the caches and the current image, nothing else.
clean_server() {
  remote "rm -rf $(q "$dir/$commit"); docker image ls --format '{{.Repository}}:{{.Tag}}' tsuburu-android-build | grep -vxF $(q "$image") | xargs -r docker image rm > /dev/null" || {
    echo "could not clean up on the build server; the package here is fine" >&2
  }
}

command="${1:-}"
ref="${2:-}"
[ -n "$ref" ] || usage
case "$command" in
  build) repo="${3:-}"; [ -n "$repo" ] || usage ;;
  fetch) ;;
  *) usage ;;
esac
host="${TSUBURU_BUILD_HOST:?set TSUBURU_BUILD_HOST to the ssh host of the build server}"
dir="${TSUBURU_BUILD_DIR:?set TSUBURU_BUILD_DIR to the tsuburu project folder on the build server}"

commit="$(resolve_commit)"
job="job-tsuburu-apk-${commit:0:12}"
dockerfile_sum="$(shasum -a 256 "$here/tools/android-build/Dockerfile")"
image="tsuburu-android-build:${dockerfile_sum:0:12}"

umask 077
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

if [ "$command" = build ]; then
  check_tag
  if [ -n "$(remote "docker ps -aq --filter name=^$(q "$job")\$")" ]; then
    echo "$job already exists on the build server; use build-apk.sh fetch $ref" >&2
    exit 1
  fi
  check_headroom
  ship_source
  ensure_image
  check_headroom
  start_job "$memory_limit"
fi

finish_job
fetch_output
place_output
clean_server
