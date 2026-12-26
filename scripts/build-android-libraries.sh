#!/usr/bin/env bash
# Build and stage the Material Android application library. The caller sets
# the NDK compiler and linker for the target. Gradle bundles PDFium separately.
set -euo pipefail

usage() {
  printf 'Usage: %s <jni folder> [--target <Rust target>] [--debug | --local-debug]\n' "$0" >&2
  exit 1
}

(($# >= 1)) || usage
jni_dir="$1"
shift
target=aarch64-linux-android
profile=release
while (($#)); do
  case "$1" in
    --target)
      (($# >= 2)) || usage
      target="$2"
      shift 2
      ;;
    --debug | --local-debug)
      [[ "$profile" == release ]] || usage
      if [[ "$1" == --local-debug ]]; then
        profile=android-dev
      else
        profile=debug
      fi
      shift
      ;;
    *) usage ;;
  esac
done

project_dir="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
arguments=(--locked --manifest-path "$project_dir/platform/android/Cargo.toml"
  --target "$target" --lib)
case "$profile" in
  release) arguments+=(--release) ;;
  android-dev) arguments+=(--profile android-dev) ;;
esac
cargo build "${arguments[@]}"

library=libflectar_mail_android.so
built="${CARGO_TARGET_DIR:-$project_dir/target}/$target/$profile/$library"
mkdir -p "$jni_dir"
app="$jni_dir/$library"

# Cargo replaces its output on a rebuild. Keep the staged copy of the previous
# build valid until the replacement is ready, and avoid copying on the HDD.
if [[ ! "$built" -ef "$app" ]]; then
  staging=$(mktemp -d "$jni_dir/.native.XXXXXXXX")
  trap 'rm -f -- "$staging/app"; rmdir -- "$staging"' EXIT
  if ln "$built" "$staging/app" 2>/dev/null; then
    mv -f -- "$staging/app" "$app"
  elif ! cmp -s "$built" "$app"; then
    cp "$built" "$staging/app"
    mv -f -- "$staging/app" "$app"
  fi
fi
