#!/usr/bin/env bash
# Cross-build the full API scenarios and execute prepare/restart/verify on a
# real Android device. The caller must supply an adb serial; emulators are not
# accepted as substitutes for physical-device verification.
set -uo pipefail

SERIAL="${1:?usage: run-android.bash <adb-serial> [rust-android-target]}"
TARGET="${2:-aarch64-linux-android}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE_DIR="$(cd "$SCRIPT_DIR/../../.." && pwd)"
REPO_ROOT="$(cd "$CRATE_DIR/../.." && pwd)"
OUT_DIR="$REPO_ROOT/.kimchi/docs/sandbox-embedded-runs"
mkdir -p "$OUT_DIR"
export CARGO_TARGET_DIR="$REPO_ROOT/target/api-scenarios-standalone"

if [[ "$SERIAL" == emulator-* ]]; then
  printf 'an emulator serial is not physical-device verification: %s\n' "$SERIAL" >&2
  exit 2
fi
if [[ "$SERIAL" == *:* ]]; then
  adb connect "$SERIAL" >"$OUT_DIR/android-connect.log" 2>&1
  cat "$OUT_DIR/android-connect.log"
fi
if ! adb -s "$SERIAL" get-state >"$OUT_DIR/android-state.txt" 2>&1; then
  cat "$OUT_DIR/android-state.txt" >&2
  exit 2
fi
qemu="$(adb -s "$SERIAL" shell getprop ro.kernel.qemu | tr -d '\r')"
if [[ "$qemu" == "1" ]]; then
  printf 'refusing emulator verification; attach a physical device\n' >&2
  exit 2
fi
{
  adb -s "$SERIAL" shell getprop ro.product.model
  adb -s "$SERIAL" shell getprop ro.product.device
  adb -s "$SERIAL" shell getprop ro.product.cpu.abi
  adb -s "$SERIAL" shell getprop ro.build.version.release
} >"$OUT_DIR/android-device.txt"
cat "$OUT_DIR/android-device.txt"

case "$TARGET" in
  aarch64-linux-android) NDK_PREFIX=aarch64-linux-android; SUFFIX=aarch64-linux-android ;;
  x86_64-linux-android) NDK_PREFIX=x86_64-linux-android; SUFFIX=x86_64-linux-android ;;
  armv7-linux-androideabi) NDK_PREFIX=armv7a-linux-androideabi; SUFFIX=armv7-linux-androideabi ;;
  i686-linux-android) NDK_PREFIX=i686-linux-android; SUFFIX=i686-linux-android ;;
  *) printf 'unsupported Android target: %s\n' "$TARGET" >&2; exit 2 ;;
esac
NDK="${NDK_HOME:-}"
if [[ -z "$NDK" && -n "${ANDROID_HOME:-}" && -d "$ANDROID_HOME/ndk" ]]; then
  NDK="$ANDROID_HOME/ndk/$(ls -1 "$ANDROID_HOME/ndk" | sort -V | tail -1)"
fi
TC="$NDK/toolchains/llvm/prebuilt/linux-x86_64"
CLANG="$TC/bin/${NDK_PREFIX}24-clang"
[[ -x "$CLANG" ]] || CLANG="$(ls "$TC"/bin/"${NDK_PREFIX}"*-clang 2>/dev/null | sort -V | head -1)"
if [[ -z "${CLANG:-}" || ! -x "$CLANG" ]]; then
  printf 'no NDK clang wrapper for %s under %s\n' "$NDK_PREFIX" "$TC" >&2
  exit 2
fi
LINKER_VAR="CARGO_TARGET_$(printf '%s' "$TARGET" | tr '[:lower:]-' '[:upper:]_')_LINKER"

cd "$REPO_ROOT"
PATH="$TC/bin:$PATH" env \
  "CC_$SUFFIX=$CLANG" \
  "CXX_$SUFFIX=${CLANG}++" \
  "AR_$SUFFIX=$TC/bin/llvm-ar" \
  "$LINKER_VAR=$CLANG" \
  cargo build --manifest-path "$CRATE_DIR/examples/api_scenarios/Cargo.toml" --target "$TARGET" \
  >"$OUT_DIR/android-build.log" 2>&1
build_status=$?
cat "$OUT_DIR/android-build.log"
if ((build_status != 0)); then
  exit "$build_status"
fi

BINARY="$REPO_ROOT/target/api-scenarios-standalone/$TARGET/debug/api_scenarios"
REMOTE="/data/local/tmp/sandbox-embedded-api-$$"
adb -s "$SERIAL" shell mkdir -p "$REMOTE" || exit 1
cleanup() {
  adb -s "$SERIAL" shell rm -rf "$REMOTE" >/dev/null 2>&1 || true
}
trap cleanup EXIT
adb -s "$SERIAL" push "$BINARY" "$REMOTE/api_scenarios" || exit 1
adb -s "$SERIAL" shell chmod 700 "$REMOTE/api_scenarios" || exit 1

adb -s "$SERIAL" shell "cd '$REMOTE' && ./api_scenarios --workspace '$REMOTE/workspace' --phase prepare" \
  >"$OUT_DIR/android-prepare.log" 2>&1
prepare_status=$?
adb -s "$SERIAL" shell "cd '$REMOTE' && ./api_scenarios --workspace '$REMOTE/workspace' --phase verify" \
  >"$OUT_DIR/android-verify.log" 2>&1
verify_status=$?

printf '=== Android prepare (exit %s) ===\n' "$prepare_status"
cat "$OUT_DIR/android-prepare.log"
printf '=== Android restart verification (exit %s) ===\n' "$verify_status"
cat "$OUT_DIR/android-verify.log"
if ((prepare_status != 0 || verify_status != 0)); then
  exit 1
fi
