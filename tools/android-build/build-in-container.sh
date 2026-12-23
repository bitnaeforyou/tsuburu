#!/usr/bin/env bash
# Builds the unsigned release APK inside the container tools/build-apk.sh
# starts on the build server. Run there, never by hand.
#
# Expects the source at /tsuburu (a `git archive` of the commit, nothing else),
# an empty /out, and TSUBURU_RELEASES, BUILD_COMMIT, BUILD_REF and BUILD_IMAGE
# in the environment. Leaves in /out the APK, the interface it embeds
# (web-dist.tar), BUILD-INFO, SHA256SUMS over the first two, and build.log.
set -euo pipefail

# The whole run is held to a time limit and logged, so a hung Gradle or cargo
# stops on its own and what it said survives the container.
if [ "${1:-}" != inner ]; then
  set +e
  timeout 90m "$0" inner 2>&1 | tee /out/build.log
  status="${PIPESTATUS[0]}"
  [ "$status" -ne 124 ] || echo "the build ran out of its 90 minutes" | tee -a /out/build.log
  exit "$status"
fi

: "${TSUBURU_RELEASES:?}" "${BUILD_COMMIT:?}" "${BUILD_REF:?}" "${BUILD_IMAGE:?}"
src=/tsuburu
out=/out
apk_built="$src/mobile/src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk"
lock="$src/mobile/src-tauri/Cargo.lock"

# The same mappings the build has always used. Here they are identities: the
# source, cargo and rustup already sit at the mapped names, which keeps the
# compiler's command line the same as on any machine that built it before.
export RUSTFLAGS="--remap-path-prefix=/cargo=/cargo --remap-path-prefix=/rustup=/rustup --remap-path-prefix=$src=/tsuburu"
export TSUBURU_RELEASES

lock_before="$(sha256sum "$lock")"

# The interface is embedded into the binary from web/dist as it compiles.
cd "$src/web"
npm ci
npm run build

cd "$src/mobile"
npm ci
npx tauri android build --target aarch64 --apk

# The tauri CLI does not pass --locked, so a lockfile that does not match the
# manifests would be re-resolved in silence and the package would not be the
# tagged source.
lock_after="$(sha256sum "$lock")"
[ "$lock_before" = "$lock_after" ] || {
  echo "the build changed mobile/src-tauri/Cargo.lock; the tagged lockfile is stale" >&2
  exit 1
}

[ -f "$apk_built" ] || { echo "no APK at $apk_built" >&2; exit 1; }

# Paths of this container, where the server's own paths are never seen. None
# may reach the binary: the package goes to everyone who installs it. The
# [^a-z] guard skips a string the program really carries, Android's
# /data/local/tmp/.
leak='/cache/|/root/|/opt/|/out/|[^a-z]/tmp/'
work="$(mktemp -d)"
unzip -p "$apk_built" 'lib/arm64-v8a/*.so' > "$work/lib.so"
if LC_ALL=C grep -aqE -- "$leak" "$work/lib.so"; then
  echo "the binary carries paths of the build container:" >&2
  LC_ALL=C grep -aoE -- "$leak" "$work/lib.so" | sort | uniq -c >&2
  exit 1
fi
rm -rf "$work"

cp "$apk_built" "$out/app-universal-release-unsigned.apk"
tar -C "$src/web/dist" -cf "$out/web-dist.tar" .

ndk="$(sed -n 's/^Pkg.Revision *= *//p' "$NDK_HOME/source.properties")"
build_tools="$(ls "$ANDROID_HOME/build-tools")"
tauri_cli="$(npx tauri --version)"
{
  echo "commit=$BUILD_COMMIT"
  echo "ref=$BUILD_REF"
  echo "image=$BUILD_IMAGE"
  echo "releases=$TSUBURU_RELEASES"
  echo "rustc=$(rustc -V)"
  echo "ndk=$ndk"
  echo "build-tools=$build_tools"
  echo "node=$(node --version)"
  echo "tauri-cli=$tauri_cli"
  echo "built=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} > "$out/BUILD-INFO"

cd "$out"
sha256sum app-universal-release-unsigned.apk web-dist.tar > SHA256SUMS
cat SHA256SUMS
