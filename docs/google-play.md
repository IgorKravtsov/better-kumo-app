# Better Kumo in Google Play

How the Android app gets into Google Play and how each release reaches it. The one-time steps happen in the
[Play Console](https://play.google.com/console) and need the owner; after them every release uploads itself.

## What the build already does

- `scripts/build-android-release.sh` builds both the APK (GitHub release, sideloading) and the Android App Bundle
  `dist/kumowatch-latest.aab` (Google Play). Both are signed with the same key and carry the same version code
  (minutes since 2026-01-01, so it always grows).
- Play's technical requirements are met: target SDK 36, 64-bit only (`arm64-v8a`), native libraries aligned for
  16 KB pages (check: `zipalign -c -P 16 -v 4 <apk>`).
- `.github/workflows/release.yml`, job **Google Play**: after the GitHub release it uploads the bundle to the track
  in the repository variable `GOOGLE_PLAY_TRACK` (default `internal`) with the status in `GOOGLE_PLAY_STATUS`
  (default `completed`). It does nothing until the secret `GOOGLE_PLAY_SERVICE_ACCOUNT_JSON` exists.

## One-time setup

### 1. Developer account

Create one at https://play.google.com/console/signup ($25 once, identity check). A **personal** account created
after November 2023 must run a **closed test with at least 12 testers for 14 days** before it may publish to
production; an organization account (needs a D-U-N-S number) skips that.

### 2. Create the app

Play Console → **Create app**: name `Better Kumo`, default language English (United States), **App**, **Free**.

### 3. App signing: keep the current key

Use the key the GitHub APKs are already signed with, so people can move between the GitHub APK and the Play
version without reinstalling. Release → Setup → **App signing** → *Use a different key* → **Export and upload a key
from Java keystore**, then follow its PEPK steps with `~/.config/kumowatch/android-release.jks`, alias `kumowatch`
(passwords in `~/.config/kumowatch/android-signing.properties`; CI has the same key in `ANDROID_KEYSTORE_B64`).
The same key then also serves as the upload key.

If Google generates the signing key instead, Play installs and GitHub APKs can't update each other: users would
have to uninstall one to install the other.

### 4. First upload, by hand

Google Play takes the first bundle only through the Console. Build it (`scripts/build-android-release.sh`, or take
`android-play` from a release run's artifacts) and upload it in Testing → **Internal testing** → Create release.

### 5. Automatic uploads

1. Google Cloud console: create a project (or use any), enable the **Google Play Android Developer API**, create a
   service account and a JSON key for it.
2. Play Console → **Users and permissions** → Invite new users → the service account's email → app *Better Kumo* →
   *Release to testing tracks* (add *Release to production* once production is open).
3. GitHub → repository Settings → Secrets and variables → Actions:
   - secret `GOOGLE_PLAY_SERVICE_ACCOUNT_JSON`: the whole JSON key;
   - variable `GOOGLE_PLAY_TRACK`: `internal`, later `alpha` (closed testing) or `production`;
   - variable `GOOGLE_PLAY_STATUS`: `draft` while the app has never been published, then remove it (`completed`).

### 6. App content (Policy → App content)

| Section | Answer |
|---|---|
| Privacy policy | https://github.com/IgorKravtsov/better-kumo-app/blob/main/docs/privacy.md |
| App access | All functionality needs a Kumospace account. Give the reviewers a test Kumospace account (email + password, a space they can enter) and the steps: open the app → Sign in with browser → sign in → open a space. |
| Ads | No ads |
| Content rating | Questionnaire, category *Communication*: users can talk to each other and share photos; no other content. |
| Target audience | 18 and over |
| News app | No |
| Data safety | See below |
| Government app, financial features, health | No |
| Foreground service permissions | See below |

**Data safety.** Data is encrypted in transit: yes. Users can ask for deletion: through Kumospace (link to the privacy
policy). No data is shared with third parties for their own purposes. Collected (all *not optional* except where
noted, purpose *App functionality*, none processed ephemerally):

- Personal info: email address, name, user IDs (Kumospace sign-in and profile);
- Messages: other in-app messages (chat);
- Photos and videos: photos (chat attachments, optional);
- Audio: voice (calls, optional);
- Files and docs (chat attachments, optional).

**Foreground services.** The app declares two:

- `microphone` (CallService): keeps a call running with the screen off. Choose *Microphone*; the video shows joining a
  room call, locking the phone and still being heard.
- `specialUse` (RelayService, CallService): keeps the connection to Kumospace open so messages and nudges arrive as
  notifications. Describe it as: "Kumospace has no push notifications for third-party clients; the service keeps the
  user's own chat connection open while they choose to receive alerts, and stops when they turn alerts off." Google
  may reject `specialUse` for this; the fallback is ntfy delivery through the desktop app (no foreground service).

### 7. Store listing (Grow → Store presence → Main store listing)

Images are in `packaging/google-play/`: `icon-512.png` (app icon), `feature-graphic.png` (1024×500; edit
`feature-graphic.svg` and render with `rsvg-convert feature-graphic.svg | magick - -alpha off feature-graphic.png`).
Phone screenshots: at least 2, 1080×1920 or larger, from the demo relay
(`cargo run -p kumo-relay --example demo_relay`), never with real colleagues' names.

**App name** (30 characters max)

```
Better Kumo
```

**Short description** (80 max)

```
Unofficial Kumospace client: chat, office, calls and alerts on your phone.
```

**Full description** (4000 max)

```
Better Kumo puts your Kumospace office on your phone.

CHAT
Direct messages, groups and channels with threads, reactions, photos, GIFs and Markdown.

OFFICE
See your floors, rooms and who is where, with statuses and search.

CALLS
Join the audio and video call of any room, and keep talking with the screen off.

NOTIFICATIONS
Messages, @mentions, nudges, knocks, broadcasts and people joining your floor, with separate switches for
Available, Away and Focusing, and a home screen widget to turn them on or off in one tap.

WITH YOUR COMPUTER
Pair it with the free Better Kumo desktop app (macOS, Windows, Linux) to see the live floor map of your desktop,
move your avatar, change rooms and floors, follow people, set your status, nudge colleagues and take your desktop's
call on the phone.

Better Kumo is open source: https://github.com/IgorKravtsov/better-kumo-app
No ads, no analytics, no servers of its own: it talks only to Kumospace.

Better Kumo is an unofficial app. It is not made, endorsed or supported by Kumospace. Kumospace is a trademark of
its owner. You need a Kumospace account.
```

Category *Business* (or *Communication*), contact email: the developer account's, website: the GitHub repository.

## Policy risks

- **Impersonation / intellectual property.** The listing must say clearly that the app is unofficial (it does,
  above) and must not use Kumospace's logo or screenshots of their own apps. Kumospace can still file a complaint
  that takes the app down.
- **Foreground service `specialUse`**, see above.
- **Cleartext traffic** (`usesCleartextTraffic`) is allowed; it is there for the pairing with a computer on the local
  network.
