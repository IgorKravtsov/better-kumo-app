# Agent notes

## Releases

A release pull request must:

- be titled `[Release] X.Y.Z` (e.g. `[Release] 0.2.17`). `[Release]` turns off the AI code review for it; CI skips
  every job, since a version bump touches no build (see below).
- carry the label `autosquash` (`gh pr create --label autosquash` or `gh pr edit <n> --add-label autosquash`). The
  Autosquash workflow turns on GitHub's auto-merge: GitHub squash-merges it as `Release X.Y.Z (#N)` once the required
  checks pass. Do not merge it by hand.

Steps: branch `release-X.Y.Z`; `scripts/bump-version.sh` (next patch; or `minor`, `major`, an exact `X.Y.Z`) sets
the version in `core/Cargo.toml`, `core/Cargo.lock`, `apps/ios/project.yml` and `apps/android/app/build.gradle.kts`;
open the pull request as above. After the merge, Autosquash tags the merge commit `vX.Y.Z` and starts
`.github/workflows/release.yml`, which builds and publishes; do not push the tag yourself.

## What CI and the release build

`scripts/changed-targets.py BASE` says which builds a change touches (`android=false`, …): a target's own paths,
the directories of the crates it links with their workspace dependencies, the Cargo files, the workflows; a version
bump alone touches nothing. CI skips the jobs a pull request (or a push to `main`) does not touch, and a skipped job
passes its required check. A release puts the previous published x.y.z release's Android `.apk` and iPhone `.ipa` on
the new one, under their own names, when nothing they are built from changed since that release
(`scripts/reuse-release-build.sh`); Google Play then stays as it is. The script cannot see a new Rust, NDK or Xcode or
a new signing key: the repository variable `RELEASE_REBUILD` set to `true` makes the release build them again. When a
new app or job reads files the script does not list, add them to its `TARGETS`.

## Pull requests

Every pull request an agent opens into `main` carries the label `autosquash` from the start
(`gh pr create --label autosquash`; for one opened without it, `gh pr edit <n> --add-label autosquash`), so it merges
by itself once CI passes. Leave it off only when the user asks for the pull request to wait (a draft, a review first).

## Merging

A ruleset on `main` requires the CI checks `core`, `windows`, `desktop`, `web`, `watcher`, `android` and `ios`
(`desktop` passes when both Better Kumo Desktop runs, Linux and Windows, pass or are skipped). Merge a pull request
only when they pass; the owner may bypass them (`gh pr merge --admin`), agents do so only when told to. The label
`autosquash` on any pull request into `main` means "merge it by itself once CI passes"; it can be added at any time,
and removing it turns auto-merge off. A `[Release]` title must be exactly `[Release] X.Y.Z` with the version in
`core/Cargo.toml`, or Autosquash refuses to turn auto-merge on; it checks again on every push and title edit and turns
auto-merge off when the check fails. Fixing it (a push or a title edit) turns auto-merge on again while the label is
still there; only after a push to a fork's pull request does a maintainer have to add the label again.
