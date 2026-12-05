#!/usr/bin/env bash
# Standalone crates (core/libs/, ADR 0004) know nothing about Kumo. Fails when:
# - a crate under core/libs/ depends on a kumo-* crate (normal, dev or build), or is named kumo-*;
# - a crate under core/crates/ is not named kumo-*;
# - a lib's manifest inherits from the workspace, or lacks publish = false, description or license;
# - a lib's source mentions Kumo or Kumospace.
# With --check it also builds each lib on its own, so none leans on features another crate turns on.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
core="$root/core"
meta="$(cargo metadata --manifest-path "$core/Cargo.toml" --format-version 1 --no-deps)"
fail=0
problem() {
  echo "check-libs: $*" >&2
  fail=1
}

libs="$(jq -r --arg dir "$core/libs/" \
  '.packages[] | select(.manifest_path | startswith($dir)) | .name' <<<"$meta")"
crates="$(jq -r --arg dir "$core/crates/" \
  '.packages[] | select(.manifest_path | startswith($dir)) | .name' <<<"$meta")"

for name in $crates; do
  [[ $name == kumo-* ]] || problem "core/crates/$name is not named kumo-*"
done

for name in $libs; do
  [[ $name == kumo-* ]] && problem "core/libs/$name must not be named kumo-*"
  deps="$(jq -r --arg n "$name" \
    '.packages[] | select(.name == $n) | .dependencies[].name' <<<"$meta")"
  for dep in $deps; do
    [[ $dep == kumo-* ]] && problem "$name depends on $dep"
  done
  manifest="$(jq -r --arg n "$name" '.packages[] | select(.name == $n) | .manifest_path' <<<"$meta")"
  dir="$(dirname "$manifest")"
  grep -q 'workspace *= *true' "$manifest" && problem "$name inherits from the workspace"
  grep -Eq '^publish *= *false' "$manifest" || problem "$name lacks publish = false"
  grep -Eq '^description *=' "$manifest" || problem "$name lacks a description"
  grep -Eq '^license *=' "$manifest" || problem "$name lacks a license"
  # grep exits 2 when one of its paths is missing, even with matches: pass only existing ones.
  sources=()
  for sub in src tests benches examples build.rs; do
    [[ -e $dir/$sub ]] && sources+=("$dir/$sub")
  done
  if ((${#sources[@]})) && grep -rniE 'kumo|kumospace' "${sources[@]}"; then
    problem "$name mentions Kumo in its source"
  fi
done

if [[ ${1:-} == --check && -n $libs ]]; then
  for name in $libs; do
    cargo check --manifest-path "$core/Cargo.toml" -p "$name" --all-targets || problem "$name does not build on its own"
  done
fi

exit $fail
