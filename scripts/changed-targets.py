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
from pathlib import Path

# core/vendor/: crates patched in by path, not workspace members, so not in `cargo metadata`.
CARGO = ["core/Cargo.toml", "core/Cargo.lock", "core/.cargo/", "core/vendor/"]
ALWAYS = [".github/workflows/", "scripts/changed-targets.py"]

# A path ending in / matches a directory; any other matches one file.
TARGETS = {
    "core": {"crates": [], "paths": ["core/", "packaging/", "scripts/check-libs.sh"]},
    "windows": {
        "crates": ["kumo-desktop", "kumo-mcp"],
        "paths": ["packaging/", "LICENSE", "scripts/build-desktop-windows.sh"],
    },
    "kumo-app": {
        "crates": ["kumo-app", "kumo-mcp"],
        "paths": [
            "packaging/",
            "LICENSE",
            "scripts/build-kumo-windows.sh",
            "scripts/build-kumo-linux.sh",
            "scripts/check-kumo-linux.sh",
            "scripts/install-kumo-linux-build-deps.sh",
            "scripts/kumo-desktop-e2e.sh",
        ],
    },
    # The crates of the web job's `cargo clippy -p …` in ci.yml.
    "web": {
        "crates": ["kumo-core", "kumo-app", "native-web-rt", "sendbird-chat", "firebase-auth-client", "giphy-client", "daily-sfu", "mediasoup-client-port", "webrtc-engine"],
        "paths": ["packaging/", "scripts/build-kumo-web.sh"],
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


def crate_dirs():
    """Directories are repo-relative, with a trailing /."""
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline", "--manifest-path", "core/Cargo.toml"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    # resolve(): cargo and git may spell the checkout differently (/tmp vs /private/tmp); outside it, ValueError.
    root = Path(git("rev-parse", "--show-toplevel").strip()).resolve()
    dirs, deps = {}, {}
    for p in meta["packages"]:
        dirs[p["name"]] = Path(p["manifest_path"]).resolve().parent.relative_to(root).as_posix() + "/"
        deps[p["name"]] = [d["name"] for d in p["dependencies"] if d.get("path")]
    # Path dependencies outside the workspace (core/vendor/) are covered by CARGO.
    deps = {n: [d for d in ds if d in dirs] for n, ds in deps.items()}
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


# The version fields scripts/bump-version.sh writes; only these may differ, and only from the old to the new version.
BUMPED = {
    "core/Cargo.lock": r'(\nname = "(?:{members})"\nversion = ){v}\n',
    "apps/ios/project.yml": r"(MARKETING_VERSION: ){v}",
    "apps/android/app/build.gradle.kts": r'(kumowatch\.versionName"\)\.orElse\(){v}',
}


def workspace_version(text):
    section = False
    for line in text.splitlines():
        if re.match(r"\s*\[", line):
            section = re.match(r"\s*\[\s*workspace\.package\s*\]", line) is not None
        elif section and (m := re.match(r'\s*version\s*=\s*"([^"]*)"', line)):
            return m.group(1)
    return None


def normalise(path, text, v, members):
    quoted = re.escape(f'"{v}"')
    if path == "core/Cargo.toml":
        out, section = [], False
        for line in text.splitlines(keepends=True):
            if re.match(r"\s*\[", line):
                section = re.match(r"\s*\[\s*workspace\.package\s*\]", line) is not None
            elif section:
                line = re.sub(r"^(\s*version\s*=\s*)" + quoted, r'\1"@VERSION@"', line)
            out.append(line)
        return "".join(out)
    names = "|".join(re.escape(m) for m in members)
    tail = "\n" if path == "core/Cargo.lock" else ""
    return re.sub(BUMPED[path].format(members=names, v=quoted), r'\1"@VERSION@"' + tail, text)


def changed_files(base, members):
    files = [f for f in git("diff", "--name-only", "--no-renames", "-z", base, "HEAD").split("\0") if f]
    old_v = workspace_version((show(base, "core/Cargo.toml") or b"").decode())
    new_v = workspace_version((show("HEAD", "core/Cargo.toml") or b"").decode())
    if not old_v or not new_v or old_v == new_v:
        return files
    out = []
    for f in files:
        if f in BUMPED or f == "core/Cargo.toml":
            old, new = show(base, f), show("HEAD", f)
            if old is not None and new is not None and normalise(f, old.decode(), old_v, members) == normalise(f, new.decode(), new_v, members):
                continue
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
        dirs, deps = crate_dirs()
        files = changed_files(base, dirs)
        paths = {n: target_paths(n, dirs, deps) for n in names}
    except (subprocess.CalledProcessError, OSError, ValueError, KeyError) as e:
        print(f"Building everything: {getattr(e, 'stderr', None) or e}".strip(), file=sys.stderr)
        for n in names:
            print(f"{n}=true")
        return
    for n in names:
        hits = [f for f in files if any(f == p or (p.endswith("/") and f.startswith(p)) for p in paths[n])]
        print(f"{n}={'true' if hits else 'false'}")
        print(f"{n}: {', '.join(hits[:5]) + (' …' if len(hits) > 5 else '') if hits else 'unchanged'}", file=sys.stderr)


if __name__ == "__main__":
    main()
