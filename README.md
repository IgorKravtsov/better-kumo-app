<div align="center">

<img src="apps/ios/Kumowatch/Assets.xcassets/AppIcon.appiconset/icon-1024.png" width="112" alt="Better Kumo icon">

# Better Kumo

**Your [Kumospace](https://www.kumospace.com) office in your pocket.**<br>
Native iPhone and Android apps plus a small tray app for macOS, Windows and Linux that lets the phone see and
control the avatar on your desktop, and sends you the office's notifications.

[Download](https://github.com/IgorKravtsov/better-kumo-app/releases/latest) · [Install](#install) · [Features](#features) · [How it works](#how-it-works) · [Full install guide](docs/install.md) · [Development](#development)

</div>

<p align="center">
  <img src="docs/images/ios-desktop.png" width="250" alt="Desktop screen: live floor map of the desktop app">
  &nbsp;
  <img src="docs/images/ios-notifications.png" width="250" alt="Notification switches per status">
  &nbsp;
  <img src="docs/images/ios-ntfy.png" width="250" alt="Delivery and ntfy topic">
</p>

> Screenshots use a demo relay with made-up people (`cargo run -p kumo-relay --example demo_relay`).

## Features

| | Phone app alone | + Better Kumo on your computer |
|---|:---:|:---:|
| Chat: DMs, groups, channels, threads, reactions, photos, GIFs, Markdown | ✅ | ✅ |
| Office: rooms, people, statuses, search | ✅ | ✅ |
| Calls in a room (audio and video) | ✅ | ✅ |
| **Desktop screen**: live floor map; move, change rooms and floors, follow people, set status, mic/camera, nudge | | ✅ |
| Take the desktop's call on the phone and hand it back | | ✅ |
| Notifications: messages, @mentions, nudges, knocks, broadcasts, Public Chat, Nearby Chat, someone joining your floor | Android (from its own connection) | ✅ iPhone and Android, via ntfy |
| Separate notification switches for Available / Away / Focusing / Unknown | Android | ✅ |
| Home screen widget: notifications on/off in one tap | Android | ✅ |
| **Your chat in Claude Code, Codex and other AI agents** (MCP): read everything, threads and images included; reply as you | | ✅ ([`kumo-mcp`](docs/install.md#66-your-kumospace-chat-in-claude-code-codex-and-other-ai-agents)) |
| **Meetings** (optional module, installed from Settings): records a conversation at the press of a button or automatically once the same people stay in earshot, transcribes it on the computer (Whisper), one Markdown file per meeting, titled by the model you pick (Claude Code, Codex, any ACP agent, a local Ollama / LM Studio) | | ✅ |

## Install

You need three things. The [full install guide](docs/install.md) explains every step, with options and fixes.

**1. On the computer where Kumospace runs: the Better Kumo tray app.**

Make sure Kumospace desktop is installed and signed in, then download Better Kumo for your system from the
**[latest release](https://github.com/IgorKravtsov/better-kumo-app/releases/latest)**:

| macOS 13+ (Apple Silicon and Intel) | Windows 10/11 (x64) | Linux (x64) |
|---|---|---|
| `brew tap igorkravtsov/tap`<br>`brew trust igorkravtsov/tap`<br>`brew install --cask better-kumo`<br><br>or download `Better-Kumo-macOS-arm64-<version>.zip` (Apple Silicon) or `Better-Kumo-macOS-x64-<version>.zip` (Intel) and move `Better Kumo.app` to `/Applications`. The first time, open it, then allow it in System Settings → Privacy & Security → **Open Anyway** (not notarized). | Download and run `Better-Kumo-Windows-x64-<version>-Setup.exe` (no administrator rights needed; running a newer one updates it). If SmartScreen warns: **More info** → **Run anyway**. Allow the firewall prompt for private networks.<br><br>No installer wanted: `Better-Kumo-Windows-x64-<version>.zip`, unzip to a folder that stays and run `Better Kumo.exe`. | Ubuntu/Debian: add the [APT repository](docs/install.md#61-install-better-kumo) and `sudo apt install better-kumo`, or install the `.deb` from the release.<br><br>Other distributions: `Better-Kumo-Linux-x64-<version>-webkit.tar.gz`. A desktop with a system tray is needed. |

The [install guide](docs/install.md#61-install-better-kumo) has step-by-step details for each system and how to
build it yourself. On first start its **Setup guide** walks you through the rest. Better Kumo then:
- restarts Kumospace with phone control on;
- signs itself in from it;
- starts the relay the phone talks to.

The guide also pairs your phone, installs the meetings module and turns on **Start at login** if you want them; all of
it is in **Settings…** later.

**2. On your phone: the Better Kumo app.**

| iPhone (any Apple ID, even free) | Android 8+ |
|---|---|
| `scripts/build-ios-device.sh --team <TEAM_ID>` with the iPhone connected by cable. Apple doesn't allow installing iPhone apps from a downloaded file. | Download `Better-Kumo-Android-<version>.apk` from the **[latest release](https://github.com/IgorKravtsov/better-kumo-app/releases/latest)** on the phone and open it; allow installing from your browser when asked. Updates install over the old version. Or build it: `scripts/build-android-release.sh --install`. |

Sign in with **Sign in with browser**, or with a sign-in link from a computer that is already signed in.

<img src="docs/images/ios-sign-in.png" width="220" alt="Sign-in screen">

**3. Connect them.**

1. Install [Tailscale](https://tailscale.com) on the computer and the phone, so the phone can reach the computer from
   anywhere.
2. In the Better Kumo menu, choose **Pair a phone…**.
3. Scan the code. On iPhone, use **Profile → Scan relay QR code**. On Android, use the camera app.

<img src="docs/images/desktop-pair.png" width="560" alt="Pairing page with QR codes">

**Notifications on iPhone** arrive through [ntfy](https://ntfy.sh):
1. In **Profile → Notifications relay**, type a topic (any hard-to-guess name) and tap **Save ntfy settings**. To use your own ntfy server instead of ntfy.sh, fill in **ntfy server** too.
2. Subscribe to the same topic, on the same server, in the ntfy app.

Android shows notifications itself by default (**This phone**). Switch to ntfy in the same place if you prefer it.

**Optional: Better Kumo Desktop, a native Kumospace client for the computer** (no browser engine; it doesn't need Better Kumo or
Kumospace desktop). From the same release: `brew install --cask better-kumo-desktop` on macOS (after the tap above) or
`Better-Kumo-Desktop-macOS-<arm64|x64>-<version>.zip`; `Better-Kumo-Desktop-Windows-x64-<version>-Setup.exe` on Windows; `sudo apt install better-kumo-desktop`
(same APT repository) or `better-kumo-desktop_<version>_amd64.deb` on Linux. Details: [install guide §6.8](docs/install.md#68-better-kumo-desktop-the-native-kumospace-client-optional).

**Kumo in a web browser:** the same client also builds for the browser (`scripts/build-kumo-web.sh`, then serve
`dist/kumo-web/`; `?demo` opens a demo Floor). Office and chat work there; calls are desktop only for now. See
[install guide §6.9](docs/install.md#69-kumo-in-a-web-browser).

## How it works

```mermaid
flowchart LR
    subgraph Phone["📱 Phone: Better Kumo app"]
        UI["SwiftUI / Compose UI"]
        Core1["Rust core (kumo-core via UniFFI)"]
        UI --> Core1
    end
    subgraph Mac["💻 Computer: macOS, Windows or Linux"]
        KS["Kumospace desktop<br/>--remote-debugging-port=9222"]
        BK["Better Kumo tray app<br/>(supervisor + relay :8790)"]
        BK -- "DevTools protocol<br/>(localhost)" --> KS
    end
    Cloud["☁️ Kumospace, Sendbird, Daily"]
    Core1 -- "chat, office, calls" --> Cloud
    KS --> Cloud
    Core1 -- "HTTP over Tailscale / Wi-Fi<br/>map, move, status, calls" --> BK
    BK -- "alerts" --> ntfy["ntfy.sh"] --> Phone
```

- **The phone app talks to Kumospace directly** for chat, the office and calls. All logic lives in a shared Rust core.
  Swift and Kotlin only draw it.
- **Better Kumo on the computer** starts Kumospace desktop with a local debugging port and reads it. It sees what the
  desktop sees: floors, rooms, people, nudges, knocks, broadcasts and Public/Nearby Chat. It runs a small **relay**
  (HTTP on port 8790, or the next free one) that the phone pairs with by QR code.
- **Notifications** come from the relay, filtered by your current status and your switches. iPhones get them through
  ntfy. Android can show them itself.

More: [architecture](docs/architecture.md) · [design decisions](docs/adr) · [glossary](GLOSSARY.md).

## Repository

| Path | What |
|---|---|
| [`apps/ios`](apps/ios) | iPhone app and widget (SwiftUI, XcodeGen) |
| [`apps/android`](apps/android) | Android app and widget (Jetpack Compose) |
| [`core`](core) | Rust workspace: `kumo-core` (protocol, chat, office, calls), `kumo-ffi` (UniFFI bindings), `kumo-relay` (relay and desktop bridge), `kumo-desktop` (Better Kumo tray app), `kumo-mcp` (MCP server for AI agents), `kumo-devtools`, `kumo-cli` |
| [`scripts`](scripts) | build and install scripts |
| [`docs`](docs) | [install guide](docs/install.md), [architecture](docs/architecture.md), [desktop CLI](docs/desktop-cli.md), [Kumospace API](docs/kumospace-api.md), [Sendbird protocol](docs/sendbird-protocol.md), [roadmap](docs/roadmap.md) |
| [`apps/watcher`](apps/watcher) | the first Node prototype; replaced by the relay, kept for reference |

## Development

Prerequisites (full list in the [install guide](docs/install.md#2-build-machine-one-time)):
- Rust with the iOS and Android targets;
- Xcode and `xcodegen`;
- the Android SDK and NDK, plus `cargo-ndk`;
- JDK 17.

```sh
cd core && cargo test                                  # the whole core: protocol, chat, relay, calls
cargo run -p kumo-cli -- --help                        # the core from a terminal: login, channels, tail-chat …
cargo run -p kumo-cli -- desktop --help                # drive the running Better Kumo Desktop (docs/desktop-cli.md)
cargo run -p kumo-relay --example demo_relay           # a relay with a made-up office, for UI work and screenshots
cargo run -p kumo-fake                                 # a stand-in Kumospace for end-to-end tests (docs/e2e-tests.md)
cargo run -p kumo-app                                  # Kumo, the native desktop client (iced), work in progress

scripts/build-core-ios.sh && (cd apps/ios && xcodegen generate && open Kumowatch.xcodeproj)
scripts/build-core-android.sh && (cd apps/android && ./gradlew :app:installDebug)
```

Re-run the `build-core-*` script after changing Rust code; `PROFILE=debug` builds faster.
Checks before a PR:

```sh
cd core && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

**Releasing:** on a branch `release-X.Y.Z`, run `scripts/bump-version.sh` (next patch; or `minor`, `major`, an exact
`X.Y.Z`). It sets the version in `core/Cargo.toml`, `core/Cargo.lock`, `apps/ios/project.yml` and
`apps/android/app/build.gradle.kts`.
Open a pull request titled `[Release] X.Y.Z` with the label `autosquash`:

- `[Release]` in the title skips the AI code review; CI (the builds) still runs.
- `autosquash`: the [Autosquash workflow](.github/workflows/autosquash.yml) turns on auto-merge, so GitHub
  squash-merges the pull request into one commit `Release X.Y.Z (#N)` once the CI checks required on `main` pass;
  then the workflow tags that commit `vX.Y.Z`, which starts the Release workflow. It acts with the secret
  `AUTOSQUASH_TOKEN`, a fine-grained token of the owner (this repository; Contents and Pull requests: read and
  write), because merges and tags made with `GITHUB_TOKEN` start no workflows.

Without the pull request, a pushed tag starts the release too:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

The [Release workflow](.github/workflows/release.yml) builds Better Kumo for macOS (Apple Silicon and Intel, plus a universal zip that earlier versions update through), Windows and Linux,
and the signed Android APK, and publishes them as a GitHub Release. It also publishes the `.deb` to the APT repository on GitHub Pages and updates
the cask in [IgorKravtsov/homebrew-tap](https://github.com/IgorKravtsov/homebrew-tap). Repository secrets:
`ANDROID_KEYSTORE_B64` and `ANDROID_KEY_PASSWORD` (APK signing), `APT_GPG_PRIVATE_KEY` (APT signing),
`TAP_DEPLOY_KEY` (write access to the tap).

The [`kumospace-devtools`](.claude/skills/kumospace-devtools/SKILL.md) skill shows how to watch what the Kumospace
desktop app sends and receives.

## License

[MIT](LICENSE) © 2026 Igor Kravtsov

> **Note:** Better Kumo is an independent project and is not affiliated with Kumospace. The debugging port gives
> local programs on that computer full access to your Kumospace session; it is not reachable from the network.
