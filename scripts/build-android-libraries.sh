#!/usr/bin/env bash
# Builds what the Android package loads into <jni folder>:
#
#   libflectar_mail_android.so       the app in Flectar Mail's own look
#   libflectar_mail_android_look.so  the app again, in the Material look
#   libflectar_mail_entry.so         what NativeActivity starts, which passes
#                                    the start on to the one of the two that
#                                    FlectarApplication loaded
#
# See "The system's look in the downloads" in docs/design-system.md. The
# caller exports the NDK's compiler and linker for Cargo. Release libraries
# for arm64 unless told otherwise. Local --debug builds can skip the
# optional Material library. CI exercises both looks even in debug.
set -euo pipefail

usage() {
  printf 'Usage: %s <NDK toolchain bin folder> <jni folder> [--target <Rust target>] [--debug [--single-look]]\n' "$0" >&2
  exit 1
}
(($# >= 2)) || usage
toolchain="$1"
jni_dir="$2"
shift 2
target=aarch64-linux-android
profile=release
single_look=false
while (($#)); do
  case "$1" in
    --target)
      (($# >= 2)) || usage
      target="$2"
      shift 2
      ;;
    --debug)
      profile=debug
      shift
      ;;
    --single-look)
      single_look=true
      shift
      ;;
    *) usage ;;
  esac
done
if [[ "$single_look" == true ]]; then
  [[ "$profile" == debug ]] || usage
  profile=android-dev
  if [[ -e "$jni_dir/libflectar_mail_android_look.so" ]]; then
    echo "Use a separate JNI directory for single-look builds." >&2
    exit 1
  fi
fi
project_dir="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
built="${CARGO_TARGET_DIR:-$project_dir/target}/$target/$profile/libflectar_mail_android.so"

build() {
  local arguments=(--locked --manifest-path "$project_dir/platform/android/Cargo.toml"
    --target "$target" --lib)
  case "$profile" in
    release) arguments+=(--release) ;;
    android-dev) arguments+=(--profile android-dev) ;;
  esac
  cargo build "${arguments[@]}" "$@"
}

mkdir -p "$jni_dir"
build
app="$jni_dir/libflectar_mail_android.so"
entry="$jni_dir/libflectar_mail_entry.so"
if [[ "$single_look" == true ]]; then
  # Cargo replaces the output on a rebuild. Check the file identity each
  # time rather than trusting timestamps or copying a GiB on every run.
  # Temporary files have no .so extension, even if the build is interrupted.
  staging=$(mktemp -d "$jni_dir/.native.XXXXXXXX")
  trap 'rm -f -- "$staging/app" "$staging/entry"; rmdir -- "$staging"' EXIT
  if [[ ! "$built" -ef "$app" ]]; then
    if ln "$built" "$staging/app" 2>/dev/null; then
      mv -f -- "$staging/app" "$app"
    elif ! cmp -s "$built" "$app"; then
      # Cross-volume target directories cannot use hard links.
      cp "$built" "$staging/app"
      mv -f -- "$staging/app" "$app"
    fi
  fi
  entry_output="$staging/entry"
else
  # Both builds write the same file. Each look needs an independent copy.
  cp "$built" "$app"
  build --features look-material
  cp "$built" "$jni_dir/libflectar_mail_android_look.so"
  entry_output="$entry"
fi

# The NDK names its compilers by target and the oldest Android the app runs
# on (minSdk).
"$toolchain/${target}26-clang" \
  -shared -fPIC -O2 -s -Wall -Wextra -Werror -fvisibility=hidden \
  -Wl,-soname,libflectar_mail_entry.so \
  -Wl,-z,max-page-size=16384 \
  -Wl,-z,defs \
  -o "$entry_output" \
  "$project_dir/platform/android/entry.c" \
  -ldl -llog

if [[ "$single_look" == true ]] && ! cmp -s "$entry_output" "$entry"; then
  mv -f -- "$entry_output" "$entry"
fi
