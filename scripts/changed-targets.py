#!/usr/bin/env python3
"""Which builds a change touches, so CI and the release skip the ones it does not.

    scripts/changed-targets.py BASE [TARGET...]    # prints TARGET=true|false, one per line

A target is touched when a file it is built from differs between BASE and HEAD: its own paths, the
directories of the Rust crates it links (with all their workspace dependencies, from `cargo metadata`),
the workspace's Cargo files, the workflows and this script. A version bump alone
(scripts/bump-version.sh) touches nothing. When BASE is empty or unknown, every target is touched.
"""

import json
import re
import subprocess
import sys

CARGO = ["core/Cargo.toml", "core/Cargo.lock", "core/.cargo/"]
ALWAYS = [".github/workflows/", "scripts/changed-targets.py"]

# crates: the workspace packages the target builds; paths: everything else it reads (prefixes).
TARGETS = {
    "core": {"crates": [], "paths": ["core/", "packaging/", "scripts/check-libs.sh"]},
    "windows": {
        "crates": ["kumo-desktop", "kumo-mcp"],
        "paths": ["packaging/", "scripts/build-desktop-windows.sh"],
    },
    "kumo-app": {
        "crates": ["kumo-app", "kumo-mcp"],
        "paths": [
            "packaging/",
            "scripts/build-kumo-windows.sh",
            "scripts/build-kumo-linux.sh",
            "scripts/check-kumo-linux.sh",
            "scripts/install-kumo-linux-build-deps.sh",
        ],
    },
    "web": {
        "crates": ["kumo-core", "kumo-app", "native-web-rt", "sendbird-chat", "firebase-auth-client", "giphy-client"],
        "paths": ["packaging/kumo/", "scripts/build-kumo-web.sh"],
    },
    "watcher": {"crates": [], "paths": ["apps/watcher/"]},
    "android": {
        "crates": ["kumo-ffi"],
        "paths": ["apps/android/", "scripts/build-core-android.sh", "scripts/build-android-release.sh"],
    },
    "ios": {
        "crates": ["kumo-ffi"],
        "paths": ["apps/ios/", "scripts/build-core-ios.sh", "scripts/build-ios-ipa.sh"],
    },
}


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def show(rev, path):
    r = subprocess.run(["git", "show", f"{rev}:{path}"], capture_output=True)
    return r.stdout if r.returncode == 0 else None


def workspace_version(text):
    """[workspace.package] version in core/Cargo.toml, as scripts/bump-version.sh reads it."""
    section = False
    for line in text.splitlines():
        if re.match(r"\s*\[", line):
            section = re.match(r"\s*\[\s*workspace\.package\s*\]", line) is not None
        elif section:
            m = re.match(r'\s*version\s*=\s*"([^"]*)"', line)
            if m:
                return m.group(1)
    return None


def crate_dirs():
    """Each workspace package's directory (repo-relative, with a trailing /) and its workspace dependencies."""
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline", "--manifest-path", "core/Cargo.toml"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    root = git("rev-parse", "--show-toplevel").strip() + "/"
    dirs, deps = {}, {}
    for p in meta["packages"]:
        dirs[p["name"]] = p["manifest_path"][len(root) :].rsplit("/", 1)[0] + "/"
        deps[p["name"]] = [d["name"] for d in p["dependencies"] if d.get("path")]
    return dirs, deps


def target_paths(name, dirs, deps):
    spec = TARGETS[name]
    paths = ALWAYS + spec["paths"]
    if spec["crates"]:
        seen, todo = set(), list(spec["crates"])
        while todo:
            c = todo.pop()
            if c not in seen:
                seen.add(c)
                todo += deps[c]
        paths += CARGO + sorted(dirs[c] for c in seen)
    return paths


def changed_files(base):
    """Files that differ between base and HEAD, without those whose only change is the version bump."""
    files = [f for f in git("diff", "--name-only", "--no-renames", base, "HEAD").splitlines() if f]
    old_v = workspace_version((show(base, "core/Cargo.toml") or b"").decode())
    new_v = workspace_version((show("HEAD", "core/Cargo.toml") or b"").decode())
    if not old_v or not new_v or old_v == new_v:
        return files
    def bumped(path, content, v):
        quoted = re.escape(f'"{v}"'.encode())
        if path.endswith("Cargo.lock"):
            # Only the workspace's own packages: they have no `source =` line, other crates may share the version.
            return re.sub(rb"(\nversion = )" + quoted + rb"\n(?!source)", rb'\1"@VERSION@"\n', content)
        return re.sub(quoted, b'"@VERSION@"', content)

    out = []
    for f in files:
        old, new = show(base, f), show("HEAD", f)
        if old is None or new is None or bumped(f, old, old_v) != bumped(f, new, new_v):
            out.append(f)
    return out


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    base, names = sys.argv[1], sys.argv[2:] or list(TARGETS)
    for n in names:
        if n not in TARGETS:
            sys.exit(f"Unknown target {n}; known: {', '.join(TARGETS)}")
    try:
        if not base or set(base) == {"0"}:
            raise ValueError("no base")
        files = changed_files(base)
        dirs, deps = crate_dirs()
    except (subprocess.CalledProcessError, OSError, ValueError) as e:
        print(f"Building everything: {getattr(e, 'stderr', None) or e}".strip(), file=sys.stderr)
        for n in names:
            print(f"{n}=true")
        return
    for n in names:
        paths = target_paths(n, dirs, deps)
        hits = [f for f in files if any(f == p or (p.endswith("/") and f.startswith(p)) for p in paths)]
        print(f"{n}={'true' if hits else 'false'}")
        print(f"{n}: {', '.join(hits[:5]) + (' …' if len(hits) > 5 else '') if hits else 'unchanged'}", file=sys.stderr)


if __name__ == "__main__":
    main()
