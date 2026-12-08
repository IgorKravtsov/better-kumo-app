#!/bin/bash
# Usage: reuse-release-build.sh TARGET PATTERN. Prints reused=<tag> for $GITHUB_OUTPUT, or nothing: build.
# A rebuild is forced with RELEASE_REBUILD=true: what the script cannot see (a new Rust, NDK or Xcode, a new key).
set -uo pipefail
# Only reused=<tag> may reach stdout ($GITHUB_OUTPUT); everything else goes to the log.
exec 3>&1 1>&2
target="$1" pattern="$2" tmp=""
trap 'rm -rf "$tmp"' EXIT
build() { echo "$target: $1; building"; exit 0; }

[ "${RELEASE_REBUILD:-}" = true ] && build "RELEASE_REBUILD is true"
# Only a plain, published release: a prerelease's build never reached SideStore or Google Play.
prev="$(git describe --tags --abbrev=0 --match 'v[0-9]*.[0-9]*.[0-9]*' --exclude '*-*' --exclude '*+*' "${GITHUB_SHA:-HEAD}^" 2>/dev/null)" \
  || build "no earlier release"
[[ "$prev" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || build "$prev is not an x.y.z release"
[ "$(gh release view "$prev" --json isDraft,isPrerelease --jq '"\(.isDraft) \(.isPrerelease)"')" = "false false" ] \
  || build "$prev is not a published release"
[ "$(scripts/changed-targets.py "$prev" "$target")" = "$target=false" ] || build "changed since $prev"
tmp="$(mktemp -d)" || build "no temporary directory"
gh release download "$prev" --pattern "$pattern" --dir "$tmp" || build "$prev has no $pattern"
files=("$tmp"/*)
[ "${#files[@]}" -eq 1 ] && [ -s "${files[0]}" ] || build "$prev has no single non-empty $pattern"
{ mkdir -p dist && mv "${files[0]}" dist/; } || build "could not move ${files[0]}"
echo "$target: unchanged since $prev; reusing $(basename "${files[0]}")"
echo "reused=$prev" >&3
