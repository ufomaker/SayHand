#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
NDK="${ANDROID_NDK_HOME:-$SDK/ndk/28.2.13676358}"
API=26
PROFILE="${PROFILE:-all}" # all | release | debug
APP_VERSION="${APP_VERSION:-$(sed -nE 's/^[[:space:]]*versionName[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "$ROOT/android/app/build.gradle.kts" | head -n 1)}"
MILESTONE="${MILESTONE:-}"

if [[ -z "${SAYHAND_SEED_RELEASE+x}" && -f "$ROOT/.signing/preset-keys.properties" ]]; then
    export SAYHAND_SEED_RELEASE=1
    echo "==> Local preset-keys.properties detected; enabling SAYHAND_SEED_RELEASE=1"
fi

if [[ ! -d "$NDK" ]]; then
    echo "ERROR: Android NDK not found at $NDK" >&2
    exit 1
fi

HOST_TAG="darwin-x86_64"
if [[ ! -d "$NDK/toolchains/llvm/prebuilt/$HOST_TAG" ]]; then
    HOST_TAG="$(ls "$NDK/toolchains/llvm/prebuilt" | head -n 1)"
fi
TC="$NDK/toolchains/llvm/prebuilt/$HOST_TAG"

export PATH="$TC/bin:$PATH"
export ANDROID_HOME="$SDK"
export ANDROID_SDK_ROOT="$SDK"
export ANDROID_NDK_HOME="$NDK"
export CC_aarch64_linux_android="$TC/bin/aarch64-linux-android${API}-clang"
export CXX_aarch64_linux_android="$TC/bin/aarch64-linux-android${API}-clang++"
export AR_aarch64_linux_android="$TC/bin/llvm-ar"
export RANLIB_aarch64_linux_android="$TC/bin/llvm-ranlib"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TC/bin/aarch64-linux-android${API}-clang"
export CMAKE_TOOLCHAIN_FILE="$NDK/build/cmake/android.toolchain.cmake"

RUST_PROFILE="release"
if [[ "$PROFILE" == "debug" ]]; then
    RUST_PROFILE="debug"
fi

echo "==> [1/3] Building Rust core (aarch64-linux-android, $RUST_PROFILE)"
CARGO_FLAGS=(--lib --target aarch64-linux-android)
if [[ "$RUST_PROFILE" == "release" ]]; then
    CARGO_FLAGS+=(--release)
fi
(cd "$ROOT" && cargo build "${CARGO_FLAGS[@]}")

SO_SRC="$ROOT/target/aarch64-linux-android/$RUST_PROFILE/libsayhand.so"
LIBCXX_SRC="$TC/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so"
JNI_DST="$ROOT/android/app/src/main/jniLibs/arm64-v8a"
mkdir -p "$JNI_DST"
cp "$SO_SRC" "$JNI_DST/libsayhand.so"
cp "$LIBCXX_SRC" "$JNI_DST/libc++_shared.so"
echo "==> Copied libsayhand.so ($(du -h "$JNI_DST/libsayhand.so" | cut -f1)) and libc++_shared.so ($(du -h "$JNI_DST/libc++_shared.so" | cut -f1))"

echo "==> [2/3] Building Android APK(s) (PROFILE=$PROFILE)"
GRADLE_BIN=""
if [[ -x "$ROOT/android/gradlew" ]]; then
    GRADLE_BIN="$ROOT/android/gradlew"
else
    GRADLE_BIN="$(ls "$HOME"/.gradle/wrapper/dists/gradle-9.1.0-all/*/gradle-9.1.0/bin/gradle 2>/dev/null | head -n 1 || true)"
fi
if [[ -z "$GRADLE_BIN" || ! -x "$GRADLE_BIN" ]]; then
    GRADLE_BIN="$(command -v gradle || true)"
fi
if [[ -z "$GRADLE_BIN" ]]; then
    echo "ERROR: Neither gradlew nor gradle 9.1.0 found" >&2
    exit 1
fi

JAVA_HOME="${JAVA_HOME:-$(/usr/libexec/java_home -v 17 2>/dev/null || true)}"
export JAVA_HOME

printf "sdk.dir=%s\n" "$SDK" > "$ROOT/android/local.properties"

TASKS=()
if [[ "$PROFILE" == "all" || "$PROFILE" == "release" ]]; then
    TASKS+=(assembleRelease)
fi
if [[ "$PROFILE" == "all" || "$PROFILE" == "debug" ]]; then
    TASKS+=(assembleDebug)
fi
(cd "$ROOT/android" && "$GRADLE_BIN" --no-daemon "${TASKS[@]}")

echo "==> [3/3] Copying APK(s) to dist/"
mkdir -p "$ROOT/dist"

NAME_SUFFIX=""
if [[ -n "$MILESTONE" ]]; then
    NAME_SUFFIX="-${MILESTONE}"
fi

if [[ "$PROFILE" == "all" || "$PROFILE" == "release" ]]; then
    REL_SRC="$ROOT/android/app/build/outputs/apk/release/app-release.apk"
    REL_OUT="$ROOT/dist/SayHand-${APP_VERSION}-android-arm64${NAME_SUFFIX}-release.apk"
    cp "$REL_SRC" "$REL_OUT"
    ls -lh "$REL_OUT"
    shasum -a 256 "$REL_OUT"
fi

if [[ "$PROFILE" == "all" || "$PROFILE" == "debug" ]]; then
    DBG_SRC="$ROOT/android/app/build/outputs/apk/debug/app-debug.apk"
    DBG_OUT="$ROOT/dist/SayHand-${APP_VERSION}-android-arm64${NAME_SUFFIX}-debug.apk"
    cp "$DBG_SRC" "$DBG_OUT"
    ls -lh "$DBG_OUT"
    shasum -a 256 "$DBG_OUT"
fi
