# Better Kumo privacy policy

Last updated: 2026-12-07

Better Kumo is an unofficial, open-source client for [Kumospace](https://www.kumospace.com), maintained on GitHub by IgorKravtsov.
It is not made, endorsed or supported by Kumospace. This policy covers the Better Kumo apps for Android, iPhone,
macOS, Windows and Linux. The source code is at https://github.com/IgorKravtsov/better-kumo-app.

## The short version

Better Kumo has no servers of its own, no analytics, no advertising and no tracking. The developer receives none of
your data. The app talks only to Kumospace and the services Kumospace itself uses, and, if you set them up, to your
own computer and your own notification topic.

## What the app handles and where it goes

| Data | Why | Where it goes |
|---|---|---|
| Your Kumospace sign-in (email and session token) | To sign you in to your Kumospace account | Kumospace and its sign-in provider (Google Firebase). The token is stored on your device, encrypted with the system keystore. |
| Your profile, status, chats, messages, photos and files | To show and send them, as Kumospace does | Kumospace and the chat service it uses (Sendbird) |
| Microphone and camera, only while you are in a call and have turned them on | Calls in a Kumospace room | Kumospace's call services (Daily, Agora). Nothing is recorded by the phone app. |
| GIF search words | The GIF picker | Giphy |
| Notification text, if you turn on ntfy delivery | Delivering Kumospace notifications to your phone | The ntfy server you choose (ntfy.sh by default), under a topic only your devices know |
| The pairing with your computer | Letting the phone see and control Better Kumo on your computer | Directly to your computer, over your own network or the address you set; stored on both devices |
| Logs | Finding problems | Kept on your device. They leave it only if you choose **Report a problem**, which opens a GitHub issue that you review and submit yourself. |

The Kumospace, Firebase, Sendbird, Daily, Agora, Giphy and ntfy privacy policies apply to the data they receive.
Data is sent over encrypted connections (HTTPS/WSS), except the link to your own computer on your local network when
you pair without TLS.

## What the app does not do

- It does not sell or share your data with anyone.
- It does not collect analytics, crash reports or advertising identifiers.
- It does not create accounts. Your account is your Kumospace account.

## Deleting your data

Sign out in the app, or uninstall it, to remove everything it stored on the device. Your Kumospace account and its
data are managed by Kumospace: see their privacy policy to delete them.

## Children

Better Kumo is a work tool and is not directed at children under 13.

## Changes and contact

Changes to this policy are published at this address, with the date above. Questions:
[open an issue](https://github.com/IgorKravtsov/better-kumo-app/issues/new) on GitHub.
