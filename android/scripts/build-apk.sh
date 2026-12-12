#!/usr/bin/env bash
# Build the BTest Android APK(s) in a container.
#
#   android/scripts/build-apk.sh [aarch64|x86_64|all|check]     (default: all)
#
#   aarch64  release APK for phones (arm64-v8a)
#   x86_64   release APK for emulators
#   check    only `cargo check` of the app crate for aarch64-linux-android
#
# Environment:
#   BTEST_ANDROID_BUILD_DIR  cache + output base (default: android/.build); APKs go to $BUILD_DIR/out
#   BTEST_ANDROID_KEYSTORE   PKCS12 release keystore (optional; without it the debug key signs)
#   BTEST_ANDROID_KEY_ENV    file with BTEST_ANDROID_STORE_PASSWORD=… and BTEST_ANDROID_KEY_ALIAS=…
#   IMAGE                    build image (default btest-android-build:1, built from android/docker/Dockerfile)
#
# The keystore and its passwords are never copied into the source tree: the keystore directory is
# mounted read-only and the Gradle properties file lives in a private tmpfs directory that is removed
# after the build.
set -euo pipefail
HERE=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)   # android/
ROOT=$(cd "$HERE/.." && pwd)                               # repository root (the app depends on ../..)
MODE=${1:-all}
B=${BTEST_ANDROID_BUILD_DIR:-$HERE/.build}
OUT=$B/out
IMAGE=${IMAGE:-btest-android-build:1}
DOCKER=(docker); [ -w /var/run/docker.sock ] || DOCKER=(sudo -n docker)

"${DOCKER[@]}" image inspect "$IMAGE" >/dev/null 2>&1 || "${DOCKER[@]}" build -t "$IMAGE" - < "$HERE/docker/Dockerfile"
mkdir -p "$OUT" "$B/cache"
VERSION=$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' "$HERE/src-tauri/tauri.conf.json" | head -1)

NDK_BIN='$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin'
case "$MODE" in
  aarch64|x86_64) TARGETS=("$MODE") ;;
  all) TARGETS=(aarch64 x86_64) ;;
  check) TARGETS=() ;;
  *) echo "usage: $0 [aarch64|x86_64|all|check]" >&2; exit 2 ;;
esac

KEYDIR=""
cleanup() { if [ -n "$KEYDIR" ]; then rm -rf -- "$KEYDIR"; fi; }
trap cleanup EXIT
KEY_ARGS=()
if [ ${#TARGETS[@]} -gt 0 ] && [ -n "${BTEST_ANDROID_KEYSTORE:-}" ]; then
  [ -r "$BTEST_ANDROID_KEYSTORE" ] && [ -r "${BTEST_ANDROID_KEY_ENV:-}" ] || {
    echo "BTEST_ANDROID_KEYSTORE / BTEST_ANDROID_KEY_ENV not readable" >&2; exit 1; }
  KEYDIR=$(mktemp -d /dev/shm/btest-android-key.XXXXXX)
  chmod 700 "$KEYDIR"
  # shellcheck disable=SC1090
  . "$BTEST_ANDROID_KEY_ENV"
  umask 077
  printf 'storeFile=/keys/release.p12\nstorePassword=%s\nkeyAlias=%s\nkeyPassword=%s\n' \
    "$BTEST_ANDROID_STORE_PASSWORD" "$BTEST_ANDROID_KEY_ALIAS" "$BTEST_ANDROID_STORE_PASSWORD" > "$KEYDIR/keystore.properties"
  unset BTEST_ANDROID_STORE_PASSWORD
  cp "$BTEST_ANDROID_KEYSTORE" "$KEYDIR/release.p12"
  KEY_ARGS=(-v "$KEYDIR":/keys:ro -e BTEST_ANDROID_KEYSTORE_PROPERTIES=/keys/keystore.properties)
else
  [ ${#TARGETS[@]} -gt 0 ] && echo "build-apk: no release keystore given — signing with the debug key"
fi

BUILD=""
if [ "$MODE" = check ]; then
  BUILD="cd android/src-tauri && CC_aarch64_linux_android=$NDK_BIN/aarch64-linux-android24-clang \
AR_aarch64_linux_android=$NDK_BIN/llvm-ar CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$NDK_BIN/aarch64-linux-android24-clang \
cargo check --lib --target aarch64-linux-android"
else
  for t in "${TARGETS[@]}"; do
    case $t in aarch64) abi=arm64 ;; x86_64) abi=x86_64 ;; esac
    BUILD+="npx tauri android build --apk --ci --target $t
apk=\$(ls -t src-tauri/gen/android/app/build/outputs/apk/universal/release/*.apk | head -1)
install -m 644 \"\$apk\" /out/btest-android_${VERSION}_${abi}.apk
apksigner verify --print-certs /out/btest-android_${VERSION}_${abi}.apk | grep -E 'Signer #1 certificate (DN|SHA-256)' || true
"
  done
  BUILD="cd android && { [ -d node_modules ] || npm ci --no-audit --no-fund; }
[ -f src-tauri/icons/icon.png ] || npx tauri icon icon/icon.png
$BUILD"
fi

"${DOCKER[@]}" run --rm --user "$(id -u):$(id -g)" --cpus "${BUILD_CPUS:-6}" --memory "${BUILD_MEM:-12g}" \
  -e HOME=/tmp -e CI=true -e CARGO_HOME=/cache/cargo-home -e CARGO_TARGET_DIR=/cache/target \
  -e GRADLE_USER_HOME=/cache/gradle -e npm_config_cache=/cache/npm \
  "${KEY_ARGS[@]}" -v "$ROOT":/work -v "$B/cache":/cache -v "$OUT":/out -w /work \
  "$IMAGE" bash -euo pipefail -c "mkdir -p /cache/cargo-home /cache/npm /cache/gradle
$BUILD"

for t in "${TARGETS[@]}"; do
  case $t in aarch64) abi=arm64 ;; x86_64) abi=x86_64 ;; esac
  sha256sum "$OUT/btest-android_${VERSION}_${abi}.apk"
done
