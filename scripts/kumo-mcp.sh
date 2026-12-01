#!/bin/sh
# Installs kumo-mcp on Linux without Better Kumo (--help for options):
#   curl -fsSL https://igorkravtsov.github.io/better-kumo-app/kumo-mcp.sh | sh -s -- --url http://<host>:8788/mcp
set -eu

# Everything runs from the last line, so a download cut short through `| sh` runs nothing.
main() {
REPO="IgorKravtsov/better-kumo-app"
url=""
version=""
if [ "$(id -u)" = 0 ]; then dir=/usr/local/bin; else dir="$HOME/.local/bin"; fi

say() { printf '%s\n' "$@"; }
fail() { printf 'kumo-mcp.sh: %s\n' "$*" >&2; exit 1; }
usage() {
  cat <<USAGE
Installs kumo-mcp on x86-64 Linux with glibc; run it again to update.
Run it as the user whose agents use kumo-mcp: --url saves the server for that user.
  --url URL        then save this server: kumo-mcp save-remote --url URL (asks for the token)
  --version X.Y.Z  install this version instead of the latest
  --dir DIR        install into DIR (default: $dir)
USAGE
}

while [ $# -gt 0 ]; do
  case "$1" in
    --url) [ -n "${2:-}" ] || fail "--url needs a value"; url="$2"; shift ;;
    --version) version="${2:-}"; version="${version#v}"; [ -n "$version" ] || fail "--version needs a value"; shift ;;
    --dir) [ -n "${2:-}" ] || fail "--dir needs a value"; dir="$2"; shift ;;
    -h | --help) usage; exit 0 ;;
    *) fail "unknown option: $1 (see --help)" ;;
  esac
  shift
done

[ "$(uname -s)" = Linux ] || fail "this script is for Linux. On macOS and Windows kumo-mcp comes with Better Kumo."
case "$(uname -m)" in
  x86_64 | amd64) ;;
  *) fail "kumo-mcp is built only for x86-64 Linux, not $(uname -m)." ;;
esac

if command -v curl > /dev/null 2>&1; then
  get() { curl -fsSL "$1"; }
  final_url() { curl -fsSLI -o /dev/null -w '%{url_effective}' "$1"; }
elif command -v wget > /dev/null 2>&1; then
  get() { wget -qO- "$1"; }
  # GNU wget adds its own "Location: … [following]" line after the header.
  final_url() { wget -S --spider "$1" 2>&1 | sed -n 's/^ *[Ll]ocation: *\([^ ]*\).*/\1/p' | tail -n 1; }
else
  fail "needs curl or wget."
fi

if [ -z "$version" ]; then
  # /releases/latest redirects to /releases/tag/vX.Y.Z; no API call, so no rate limit.
  latest="$(final_url "https://github.com/$REPO/releases/latest" | tr -d '\r')"
  version="${latest##*/v}"
  [ -n "$version" ] || fail "could not find the latest release."
fi
printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+' || fail "not a version: $version"

tmp="$(mktemp -d)"
staged=""
trap 'rm -rf "$tmp"; [ -z "$staged" ] || rm -f "$staged"' EXIT
trap 'exit 1' INT TERM
say "Downloading kumo-mcp $version…"
get "https://github.com/$REPO/releases/download/v$version/Better-Kumo-Linux-x64-$version-webkit.tar.gz" > "$tmp/kumo.tar.gz" \
  || fail "could not download Better Kumo $version."
tar -xzf "$tmp/kumo.tar.gz" -C "$tmp" "better-kumo-$version/kumo-mcp" || fail "the download is not a Better Kumo archive."

mkdir -p "$dir"
dir="$(cd "$dir" && pwd -P)"
[ ! -d "$dir/kumo-mcp" ] || fail "$dir/kumo-mcp is a directory."
# A unique name in the same directory, so a running kumo-mcp keeps its file and the swap is atomic.
staged="$(mktemp "$dir/.kumo-mcp.XXXXXX")"
cp "$tmp/better-kumo-$version/kumo-mcp" "$staged"
chmod 755 "$staged"
"$staged" --version > /dev/null 2>&1 || fail "kumo-mcp does not run here (it needs x86-64 Linux with glibc, e.g. not Alpine)."
mv -f "$staged" "$dir/kumo-mcp"
staged=""
say "Installed $dir/kumo-mcp ($version)."

found="$(command -v kumo-mcp 2> /dev/null || true)"
if [ "$found" != "$dir/kumo-mcp" ]; then
  say ""
  if [ -n "$found" ]; then
    say "Agents would run another kumo-mcp, $found, which comes first on your PATH. Put $dir before it."
  else
    say "$dir is not on your PATH, so agents can't run kumo-mcp by name."
  fi
  quoted="'$(printf '%s' "$dir" | sed "s/'/'\\\\''/g")'"
  case "${SHELL:-}" in
    # fish reads \\ and \' inside single quotes.
    */fish) say "Run:" "" "  fish_add_path --move '$(printf '%s' "$dir" | sed -e 's/[\\]/&&/g' -e "s/'/\\\\'/g")'" ;;
    */zsh) say "Add this line to ~/.zshrc:" "" "  export PATH=$quoted:\"\$PATH\"" ;;
    *) say "Add this line to ~/.bashrc:" "" "  export PATH=$quoted:\"\$PATH\"" ;;
  esac
  say "" "then open a new terminal."
fi

if [ -n "$url" ]; then
  say ""
  # The script itself may come through a pipe, so the token prompt reads the terminal.
  if (: < /dev/tty) 2> /dev/null; then
    "$dir/kumo-mcp" save-remote --url "$url" < /dev/tty
  else
    fail "kumo-mcp is installed, but there is no terminal to ask for the token. Run: $dir/kumo-mcp save-remote --url '$url'"
  fi
fi
}

main "$@"
