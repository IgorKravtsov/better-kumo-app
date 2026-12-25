# Kumospace mobile (Android, Expo/RN, Hermes v99): backend protocol spec

Source: `decompiled.js` of the Android app 202610.24.411 (see `docs/reverse-engineering.md`) (L = line number in that file). Everything below was read from bytecode unless marked **(inferred)**.

Short version: the mobile app's REST surface is small (about 11 endpoints). Live space state (presence, rooms, teleport/join, session chat, Daily credentials) comes over `wss://ws.kumospace.com`. Persistent chat goes directly to Sendbird. Push tokens go to Sendbird, not to Kumospace.

---

## 0. Environment / constants

| Key | Value | L |
|---|---|---|
| EXPO_PUBLIC_API_URL | `https://api.kumospace.com` | 499606 |
| EXPO_PUBLIC_WS_URL | `wss://ws.kumospace.com` | 499606 |
| EXPO_PUBLIC_SENDBIRD_APP_ID | `CA71E01B-3C4B-4311-A953-B3904C6D7AD9` | 499606 |
| EXPO_PUBLIC_GOOGLE_WEB_CLIENT_ID | `927524943108-imd1omra1hn1absli84ka9n6qrjhr975.apps.googleusercontent.com` | 499606 |
| Assets | `https://assets.kumospace.com` | 427230 |

Firebase native config (not in JS; taken from `x/base/resources.arsc` with `strings`):
- `google_api_key` = `AIzaSyDMr7rTdxo97qyyVQcD5iM0VVDD8yJ6mfY`
- `google_app_id` = `1:927524943108:android:bd4b92a26e51dbea5e4c51` (sender/project number `927524943108`)
- `firebase_database_url` = `https://kumospace.firebaseio.com`, `google_storage_bucket` = `kumospace.appspot.com` → project id `kumospace` **(inferred from the DB/bucket names)**.

---

## 1. HTTP client (`@kumo/api`-style package, Metro modules 1550/1563–1568)

### Configuration
`configureKumoApiClient({baseUrl: env.EXPO_PUBLIC_API_URL, getCurrentUser, queryClient})` (L451128–451140). The QueryClient defaults are `refetchOnWindowFocus:false, staleTime:1000` (L451117). `getCurrentUser` = `getAuth().currentUser` (Firebase, L499952).

### URL building: `parseReactQueryKey(queryKey)` (L497782–497990)
- `queryKey` is an array. Every element except the last must be a string with no `/` (otherwise it throws `Expect queryKey to be an array of strings with out "/" except last that can be an object`, L497810).
- The last element is either another path segment, or an object `{params?, headers?}`.
- path = `segments.join('/')`. `params` are reduced to string values (`toString()`) and serialised with `URLSearchParams` → `path + '?' + qs` (L497870–497900, 497985).
- `headers` must be a flat `Record<string,string>`, otherwise TypeError (L497972).
- `safeFetch` builds `new URL('v1/' + path, baseUrl)` (L498295, 498541–498556). Example: `['users','me','recentSpaces',{params:{excludeDemo:'true'}}]` → `GET https://api.kumospace.com/v1/users/me/recentSpaces?excludeDemo=true`.

### Transport: `oauthFetch(url, user, init)` (L498004–498190)
- If there is a user: `idToken = await user.getIdToken()` (no forceRefresh argument, L498198), then the headers are
  `{'Content-Type':'application/json', 'Authorization':'Bearer ' + idToken, ...init.headers}` (L498069–498086), then `fetch(url.toString(), init)`.
- If there is no user: `fetch` with `{'Content-Type':'application/json', ...init.headers}` (L498183).
- If a Firebase auth error has code `auth/network-request-failed`, a synthetic `Response(undefined,{status:401})` is returned. Any other auth error is rethrown (L498110–498140).
- **No other headers** are added: no client version, no platform, no app id.
- Body: `JSON.stringify(body)` when a body is present (L498587–498592). Init passed = `{method, signal, headers, body}`.

### Response and error handling (`safeFetch`, L498265–498720)
- `res.ok && status === 204` → `undefined`. `res.ok` → `res.json()`. A JSON parse failure logs `[Kumo API] Failed to parse JSON response` and returns undefined (L498430–498460).
- `!res.ok` → `text = await res.text()`, which is parsed with zod `{title:string, detail:string}` (L498746). Then it throws
  `ApiError({title: parsed.title ?? 'Non-successful response', detail: parsed.detail ?? 'Response was not successful', reason, status, response: text})`.
  `reason` is mapped from status: 401→`unauthorized`, 403→`forbidden`, 400→`badRequest`, 500→`internalServerError`, otherwise `unknown` (L498757–498771).
- If fetch throws an Error → `ApiError{title:'Network failure', detail:'Could not connect; please try again later.', reason: networkFailure, status:-1}`. Any other throw → `'Unknown error' / 'Failed to get a response'` (L498510–498530).

### Hooks
| Helper | Behaviour | L |
|---|---|---|
| `useKumoApiQuery({queryKey,...opts})` | react-query `useQuery`, `GET` with signal and headers from the key | 498789 |
| `useKumoApiQueries` | `useQueries`, each entry `GET` | 498845 |
| `useKumoApiMutation({mutationKey, method, invalidateQueries?, onSuccess?})` | `useMutation`. `mutationFn(vars)` → `safeFetch({url, method, headers, body: vars})`, so **the mutate variables are the JSON body**. On success it invalidates each key in `invalidateQueries` | 497584–497700 |
| `useKumoApiPaginatedQuery({queryKey})` | `useInfiniteQuery`, `GET`. Each page request merges `{next: String(pageParam)}` into `params` (L498950–498965). `getNextPageParam = page => page.metadata.next`. It warns if the response is not paginated (L499040) | 498899 |
| `fetchKumoApiQuery` / `fetchKumoApiPaginatedQuery` | `queryClient.fetchQuery` / `fetchInfiniteQuery` versions of the above | 499105 / 499269 |

**Pagination shape** (`isPaginatedResponse`, L499503): `{ items: T[], metadata: { count: number, next: string|null } }`. `items` is confirmed by `pages.flatMap(p => p.items)` in useLiveUserRoles (L1488760–1488800). The next page is requested as `?…&next=<metadata.next>`.

---

## 2. REST endpoints used by the mobile app

These are all the call sites of the helpers. A full-file scan for `.useKumoApi*/.fetchKumoApi*/.safeFetch` found 22 hits: 6 are re-export getters, 6 are internal, and the rest are listed below. `EXPO_PUBLIC_API_URL` is read only once (L451131), so no other code talks to the API base.

| # | Method & path | Body / params | Hook (L) | Used for |
|---|---|---|---|---|
| 1 | `GET /v1/users/me/recentSpaces?excludeDemo=true` | – | `useRecentlyVisitedSpaces` (L1684122) | recent spaces list |
| 2 | `GET /v1/users/me/defaultSpace` | – | `useDefaultSpace({enabled})` (L1684137), used by `useSelectDefaultSpace` (L1684036). It reads `data.defaultSpace` and writes it to AsyncStorage `selected-space` | choosing the space at startup |
| 3 | `GET /v1/spaces?members=true&excludeDemo=true` | – | `useSelfSpaces` (L1488225). Consumers read `data.items[]` (`useMarkGhostChannelsAsRead` L1012738, `ProfileScreen` L1683065) | "my spaces" |
| 4 | `GET /v1/spaces/{spaceName}` | – | `useGetSpaceByName({spaceName})` (L1488201), enabled when spaceName is set | space metadata |
| 5 | `GET /v1/spaces/{spaceName}/chatConfig` | – | `useSpaceChatConfig(spaceName)` (L1488240). Response used: `{userId, sessionToken, channels:[{channel_url, unread_message_count, unread_mention_count}]}` (SendbirdManager L1689160–1689200, SpaceCard L1683758) | **Sendbird credentials** and unread counts |
| 6 | `GET /v1/spaces/{spaceName}/userRoles?includeSpaceMetadata=true[&next=…]` (paginated) | – | `useFetchUserRoles({enabled})` (L1488288). `keepPreviousData`, cacheTime and staleTime 300000. The key comes from `getUserRolesQueryKey` (L1488270). Items carry `userId, displayName, avatarUrl, role` (useNormalizedSpaceUsers L1488596–1488640); with `includeSpaceMetadata` also `spaceMetadata.timeZone`, the `timeZone` the member's client last connected with (§3), at times still URL-encoded (`America%2FNew_York`) (seen 2026-12-08). Kumo shows it as the local time on a person's card | the member directory, including offline users |
| 7 | `GET /v1/recordings/{recordingId}` | – | `fetchRecordingById` (L1688981), called from `RecordingManager` (L1688448, L1688729) when Daily reports a recording. It reads `startedBy.firebaseUid` and `layout.participants.video` | recording banner metadata |
| 8 | `POST /v1/chat/channel` | `{channelType:'user', spaceUid, userIds:[<uidA>, <uidB>]}` (self firebaseUid and the other user's uid; order inside the array **(inferred)**) | `useCreateChatChannel` (L1488168), called by `useGroupChannelOrCreateDm` (L1011498–1011560) when `sdk.groupChannel.getChannel(url)` fails with `ResourceNotFoundCode` | server-side creation of a DM Sendbird channel |
| 9 | `DELETE /v1/chat/channel/{channelUrl}/file-messages/{messageId}` | none | `useSoftDeleteFileMessage({channelUrl,messageId})` (L1488150), used by `useSoftDeleteMessage` (L1012275) for file messages | deleting a file message |
| 10 | `POST /v1/account/resetPassword` | `{email}` (lower-cased) | `useResetPassword` (L1731149), `ResetPasswordScreen` (L1730977). On success it routes to `/sign-in/password?resetEmail=` | password-reset email |

Desktop endpoints the mobile bundle does **not** call: `users/me/recentSpaces/{space}`, `users/me/profile/form/...`, `spaces/{s}/trial`, `spaces/{s}/customChannels`. Custom channels are listed directly from Sendbird instead (see §4).

Error codes surfaced: `ApiError.detail` is shown in the UI (e.g. "This chat couldn't be loaded.", L1011580).

---

## 2a. Profile, calendar and space administration (web client, read 2026-12-01)

From the official web client's bundles (downloaded read-only from the desktop app over DevTools, and its public
lazy-loaded pages); nothing was sent to confirm them.

| What | Endpoint / op |
|---|---|
| Name | `PUT /v1/users/me {displayName}`, then WS `updateUser` |
| Profile fields | `PUT /v1/users/me/profile/{space} {phoneNumber, jobTitle, description}`; WS `userProfiles` / `updateUserProfile` |
| Photo | Firebase Storage multipart upload to `avatars/{uid}/default.jpg` in `kumospace.appspot.com`, then Firebase `accounts:update {photoUrl}` |
| Calendar | `GET /v1/calendar/events?startDateTime&endDateTime` (401: no calendar connected); WS `uploadSelfCalendar {events}`, `setCensusCalendarEvent {calendarEvent}`, `sharedCalendar` |
| Reminder targets | the event's `kumoRoom` (`join` then `navigateToZone`); a Zoom/Meet/Teams/Skype link in `location` |
| Invites | `POST /v1/userInvitations/bulk {emails, spaceName, usedCsv}`; `POST /v1/invitations {spaceName, expiringTimeSelected, roomId?, zoneId?}` → `/invite/{id}` |
| Space settings | `PUT /v1/spaces/{space} {displayName, spaceDescription, disableGuestPresent, requireDesktopApp, privacySettings?}` |
| Access requests | census `connectionStatus: "pendingApproval"`; WS `handlePendingAccessRequest {action: approve\|deny, userId}` |

**Inferred:** `updateUser {avatarUrl}` after a photo upload; owners and admins answer access requests and edit space
settings; "you" in a calendar event is matched by the account email (the web client also uses the calendar account).

## 3. WebSocket `wss://ws.kumospace.com`

### URL / handshake: `buildConnectionUrl({spaceName, idToken, cachedUser})` (L1703467–1703517)
```
url = new URL(`${EXPO_PUBLIC_WS_URL}/${spaceName}`)
url.searchParams.set('timeZone', Intl.DateTimeFormat().resolvedOptions().timeZone)
url.searchParams.set('idToken', <Firebase ID token>)
url.searchParams.set('platform', 'android')        // literal in this Android bundle (iOS presumably 'ios', inferred)
if (cachedUser) url.searchParams.set('reconnectAs', JSON.stringify(cachedUser))
return encodeURI(url.href)
```
- Parameter names come from `WebSocketParams` (L426312–426330): `idToken, timeZone, platform, reconnectAs, inviteToken, name, advancedChat`. Mobile sets only the first four.
- `spaceName` = AsyncStorage `selected-space` (L1703545).
- The token comes from `getFirebaseUserIdToken(user)` (L499961). There is a `true` literal there, so it probably calls `getIdToken(true)` / force refresh **(inferred)**. It is fetched only when the Firebase user status is `registered` (L1703863–1703880).
- `cachedUser` = `selfUserEntitySelector(state)`, i.e. the last self entity. It is captured on exit from `awaitingMessages` (`cacheUser`, L1704078) and used on reconnect.
- The web client does the same (`WebSocketProvider-pEukktbP.js`, 2026-12-07): `cacheUser` keeps `users.userSelf` (the self entity from `entities`), and the next connect sets `reconnectAs` to `encodeURIComponent(JSON.stringify(userSelf))`, so the value is URL-encoded twice, as in the mobile client (`encodeURI` of the whole href).
- **Verified live (2026-12-07, `kumo-cli status-probe`):** a connection dropped without a close and opened again comes back as `available` with no message; with `reconnectAs` it keeps its `userStatus` (availability and message) and is on its Floor before any `join`.
- **Verified live (2026-12-15, `kumo-cli position-probe`):** the server puts a reconnect with `reconnectAs` at the entity's `x`/`y` (also inside a Room, and after 15 minutes away; a variant of the probe that removed them landed at 0,0). A client without `reconnectAs` stays without a Floor (2 minutes watched) until it sends `join`; `join {roomName, destination}` then puts it there, but a `join` to the Floor you are already on is ignored, so getting back on your own Floor takes `command destination` (a walk). A `join` without `destination` lands near the Floor's entrance.
- **Verified live (2026-12-17, `kumo-cli walk-probe`):** a `command destination` sent right after the first placement is taken at once (about 600 px/s, into a Room too), and on a reconnect with `reconnectAs` the Floors (`room`) arrive before the `entities` that place you. `PROBE_ZONES=1` lists the Floor's Rooms, `PROBE_RECONNECT=1` then reconnects and prints each frame, `PROBE_PEOPLE=1` only prints where your sessions are. `KUMO_TEST_STRAY=<seconds>` (Better Kumo Desktop) ends each connection after that long and reconnects without `x`/`y`, which the server places at 0,0, to check the way back on a test copy.
- Auth happens entirely in the query string. **No first message is sent by the client.** The server pushes `config`, `census`, and so on.

### Connection state machine `websocketConnection` (xstate, L1725211–1725260)
- `disconnected` --connect--> `connecting` (invoke `connectToSocket`: `new WebSocket(url)`, then `open`→`socketOpened`, `error`→`socketFailedToConnect`)
- `connecting`: on socketOpened run `setSocket` → `awaitingMessages`. On socketFailedToConnect run `setUserBanned` → `connectionFailed`.
- `awaitingMessages`: entry `clearDataBeforeConnect` (resetSpaceData and setDailyCredentials(null)), exit `cacheUser`, invoke `handleSocketMessages`. On `socketDisconnected` → `connectionFailed`. On `userBanned` → `closed`.
- `connectionFailed`: entry `closeSocket`. **After 2000 ms**: if userBanned → `closed`; else if networkConnected → `connecting`; else → `waitingForNetwork`.
- `waitingForNetwork`: waits for NetInfo `isInternetReachable` → `connecting`.
- `closed`: final, entry `clearSpaceData`.
- **Close code 4000 = user banned** (L1704000, 1704067). Any other close, an `error` while not CLOSED/CLOSING (also reported to Sentry), or NetInfo offline → `socketDisconnected`.
- **No heartbeat or ping** is implemented client-side (no ping/pong strings in app code).
- The provider exposes `{status, error, cachedSelf, connect, sendMessage, close}` (L1704315). Status values: `closed|connected|reconnecting|ready|...`. `connect()` closes any open socket first and is called whenever `selected-space` changes (L1704260–1704280).

### Framing
Each frame is JSON `{op, data}`. `sendMessage(msg)` checks `readyState===OPEN` and calls `socket.send(JSON.stringify(msg))` (L1704283–1704300). Received frames go through `safeParseJson(event.data)` and a switch on `.op` (L1725478+).

### Ops the client SENDS (all mobile call sites of `useWebSocket().sendMessage`)
| op | data | Where (L) | Purpose |
|---|---|---|---|
| `join` | `{roomName, teleportTarget:{type:'user', userId}}` where roomName = target user's `roomName` (floor) | `useTeleporter` (L749886–749990) | teleport to a user ("join"). Rejected client-side if the user is in the lobby. **Kumowatch no longer sends it.** Sent with the target's Firebase uid it was rejected with "Sorry your desired user cannot be found in this space" (2026-11-24; whether the server wants the census id, or the uid was ambiguous because the target was in the space from two devices, is unverified). The web client never uses `teleportTarget: user`: it sends `join {roomName}` and then `command navigateToUser {userId: <census id>}`, as it does for calendar events (`join {roomName}` then `navigateToZone`) (`SpacePage-BqaQev5S.js`, `SharedSettingsModal-BefivC9k.js`, 2026-11-24). The phone joins only people in a room, with the zone join below: the official app refuses the common area too, and the phone hears only its own zone (§5). The desktop bridge enters the person's floor with `join {roomName}`, then sends `navigateToUser` **(inferred)** |
| `join` | `{roomName: zone.floorId, teleportTarget:{type:'zone', zoneId}}` | `useTeleporter` (L749950–749980) | join a room/zone. "Can't join common area" if no zoneId |
| `join` | same as above plus `password` | `useTeleporter` retry (L750060–750100) | password-protected room |
| `join` | `{}` | `LeaveCall` (L792664) | leave the call or room (then leaves the Daily call) |
| `emote` | `{emoji}` | `Emojis` (L935878) | emoji reaction |
| `chat` | `{message, range, participantIds, recipientId, zoneId}` with range = route param, default `nearby` (L1680497); participantIds = `useUserFirebaseIdsForRoom(roomId, floorId)`; zoneId = self `roomId`, undefined if null. In bytecode `recipientId` gets the same register as `range`, probably a decompiler artefact, so treat it as unset **(inferred)** | `SessionChatChannel` (L1680652–1680676) | ephemeral nearby/room chat (not Sendbird) |
| `refreshDailyToken` | (no data) | `onUpdateMeetingState` onError (L1686686–1686697), after `min(1000*n, 3000)` ms backoff when Daily join fails | asks the server for a fresh Daily token |

The shared protocol package defines further client ops that mobile **never calls** (L434510–434700, L434780–434840): `interactFurniture{roomId,furnitureId}`, `pushApp{roomId,furnitureId}`, `openDoor/closeDoor{roomId,zoneId,wallSegmentId}`, `timerAction`, `playSound{id,url,range,overrideMute,notificationType}`, `openApp{roomId,furnitureId}`. The `MessageType` enum also lists: `chat, privateMessage, startBroadcast, endBroadcast, pushApp, setUserStatus, setNetworkThreshold, setCensusCalendarEvent, setCurrentCalendarEvent, startGalleryView, endGalleryView, refreshDailyToken, startScreenshare, stopScreenshare, joinScreenshare, leaveScreenshare, cursorPosition, stampEmoji, updateUser, updateUserProfile, userProfiles, handlePendingAccessRequest, startMeeting, stopTranscribing, endMeeting, transcribeRawAudioData, uploadSelfCalendar, deafenSelf, floorEntryUpdated, userSettings`. The status/availability change op is presumably `setUserStatus` or `updateUser`, but mobile has no sender for it, so its payload is not visible here **(inferred)**.

### More client ops used by the web/desktop app (from its bundle)

| op | data | purpose |
|---|---|---|
| `command` | `{action: "destination", x, y}` | walk to a point on the current floor (click to move) |
| `command` | `{action: "navigateToZone", zoneId}` | walk into a room |
| `command` | `{action: "followUser" \| "stopFollowing" \| "removeFollower", userId}` | follow a person (census id) |
| `command` | `{action: "navigateToUser", userId}` | walk to a person (census id). The web client offers this "Go To" only when the person is on your floor. The desktop bridge reaches someone on another floor by sending `join {roomName: <their floor>}` and then this command, the order the web client uses for `join` + `navigateToZone` **(inferred for people)** |
| `join` | `{roomName: <floorId>, destination?: {x, y}}` | change floor |
| `setUserStatus` | `{availability: available\|away\|focusing, message, setBy?}` | status |
| `nudge` | `{userId: <census id>}` | nudge someone |
| `chat` | `{message, range: "nearby", zoneId?, participantIds}`. `zoneId` is your own zone (`usersMap[censusSelf.id].zoneId`), left out outside a zone. `participantIds` are the sorted Firebase uids of everyone on the floor who shares your zone, or, when neither of you is in a zone, who stands within `roomConfig.room.audioRange` (`"room"` means the whole floor); empty without an `audioRange`. The web client does not add its own message locally; it lists every `notification` `chat`, its own included, so the server echoes it back to the sender **(inferred)** (`SpacePage-BfLB7cqw.js`, `permissions-8azH2ERc.js`, 2026-11-18) | Nearby Chat |
| `openDoor` / `closeDoor` | `{roomId: <Floor id>, zoneId, wallSegmentId}`; the wall segment is the Zone's first one with `behavior.type: "door"` | a click on a Door (or the `O` key for your own room's Door) sends `openDoor` when the Zone's `status` is `closed`, else `closeDoor` (guests may not close). Sent from **outside** the room, `openDoor` knocks: the people inside get `notification` `doorKnock` and the sender sees "You knocked on the Door" **(inferred: the web client has no separate knock op)**. The knock prompt's "Open Door" sends `openDoor` only when the knock's `roomId`/`zoneId` are yours and the room is closed |
| `setHandRaised` | `{isHandRaised: bool}` | raise or lower your hand (`!self.handRaisedTimestamp`). A lowered hand is a falsy `handRaisedTimestamp` on your entity, `null` **(inferred: the web client only tests it for truthiness)**; Kumo treats `null` and `0` as lowered and an absent field as unchanged |
| `requestFollow` | `{userId: <census id>}` | ask someone on your Floor to follow you; they get `notification` `requestFollow {requesterId}` and answer with `command followUser {userId: requesterId}` |
| `command` | `{action: "stopFollowing", userId: <whom you follow>}` / `{action: "removeFollower", userId: <your follower>}` | "Unfollow" / "Unfollow me" on a profile card. Follow, unfollow and request follow are offered only for people on your Floor. Who follows whom is the entity field `followingUserId` (census id) |
| `join` | `{roomName, password, destination?}` | a password Floor (`rooms[].privacySettings.type == "password"`): "This Floor requires a password". Members and Floor managers skip the prompt; the server answers others with `error` `ROOM_PASSWORD_REQUIRED` (or `ROOM_PASSWORD_INCORRECT`) |
| `deafenSelf` | `{isDeafened: <your current soundEnabled>}` | the dock's **Sound** ("Toggle sounds"; behind the feature gate `DeafenSelf`): the web client sends the entity's current `soundEnabled`, so `true` turns sound off and `false` back on; the server answers with your entity's new `soundEnabled` |
| `muteParticipant` | `{mutedId: <census id>}` | **Mute** on someone's card, offered to members and up (`role >= member`) while that person is not muted; the muted person gets `hostMute` |
| `setNetworkThreshold` | `"good"` \| `"low"` \| `"very-low"` (a bare string) | your call's network quality, sent once ready for user updates and on every change (Daily's `good`/`warning`/`bad` mapped; `unknown` → `good`); others see it as your entity's `networkThreshold` |
| `startBroadcast` / `endBroadcast` | `{type: "camera"\|"screen", range}` / `{broadcastId}` | a Broadcast; see "Calls on the Floor" below |
| `emote`, … | | other UI actions |

Doors, follows, hands and the password Floor above were read from the live web bundle (`SpacePage-BqaQev5S.js`,
`SharedSettingsModal-BefivC9k.js`, `WebSocketProvider-BEBMJbmZ.js`, 2026-12-01, over CDP, read-only). A Zone's Door state is
its `status` (`open`/`closed`) in `zones` deltas; a closed room keeps video and presentations private to it.

### Calls on the Floor: sound, host mute, network, Broadcasts (verified 2026-12-01)

Read from the web bundle (`SpacePage-BqaQev5S.js`, `main-DFV3TZ-0.js`, `permissions-a10tkaQQ.js`,
`SharedSettingsModal-BefivC9k.js`, `WebSocketProvider-BEBMJbmZ.js`, dumped earlier over CDP, read-only); nothing was
sent. Kumo implements each rule below; the ops' JSON is pinned by `kumo-core`'s `call_ops_match_the_web_client` test.

- **Whom you hear** (`permissions` `kn`): someone in your Zone, or, when neither of you is in a Zone, someone within
  `audioRange` world pixels (`"room"`: the whole Floor). The web client subscribes to their Daily audio only then.
- **Volume** (`main` `IS`, applied to each Daily `<audio>` element): there is **no fall-off with distance**. The
  volume is 0 or 1: 0 while your `soundEnabled` is false and for the presenters of a camera Broadcast (their voice
  comes with the Broadcast); 1 for someone in your Zone (kept 1.2 s after they leave it), for everyone on a `"room"`
  Floor, and outside Zones within `audioRange + 320` px; else 0. As subscription stops at `audioRange`, everyone you
  are subscribed to plays at full volume.
- **Sound off** (`deafenSelf`): no call audio and no notification sounds (`playSound` and the alert sounds check
  `soundEnabled`). The avatar's first status badge is sound-off.
- **Avatar badges** (`SharedSettingsModal-BefivC9k.js` and its CSS, read 2026-12-02): one 56 px circle (2 px white
  border, `0 2px 4px` shadow at 30 %, `top: -20px; right: -20px` on the 160 px avatar) with a 32 px icon, the first
  that applies: disconnected (grey `#adaba5`, `Warning`, behind a feature gate), sound off (`#c37fed` purple,
  `Deafen` = headphones), away (`#dc8250`, `Coffee`), presenting a Broadcast (white, blue icon), sharing a screen in
  view, hand raised (`#e1e51b`, black `HandUp`). Focusing has no badge of its own; it turns the sound off, so focusing
  people wear the purple headphones (the status menu's Focusing icon is `Deafen` too). A muted microphone is no badge:
  it is a 24 px `#e25e58` circle with a white `MicOffFilled` after the name on the plate, while in the call.
- **Mute on entering a Room**: a Zone's `muteOnEnter` ("Mute users automatically when entering Room", Zone settings;
  on by default in the form). The web client has no code that acts on it, so the server mutes whoever enters,
  presumably with `hostMute` **(inferred)**.
- **`hostMute`** (no data): the web client dispatches `ks.hostMute` and turns the microphone off, without a toast.
- **Network quality**: daily-js's `network-quality-change` threshold, sent as `setNetworkThreshold` (above) and shown
  on others' avatars from `networkThreshold`. Kumo has no daily-js; it measures packet loss from libwebrtc's stats
  every 2 s (`kumo-core::call::NetworkMeter`).
- **Broadcasts**: `broadcastStarted {id, type, hostUserId, presenterIds, range}` / `broadcastEnded {broadcastId}`;
  the media is **Agora's**, not Daily's (the bundle embeds AgoraRTC: `user-published`, `RemoteAudioTrack.setVolume`).
  `broadcastStarted` also carries the Agora `appId`, `channel` and `token`. Kumo watches them with its own Agora
  audience client ("Broadcasts' media" and "Agora audience protocol" below); it does not start them.
- **Present** (dialog `Vj`): sources `camera`, `screen`, `window` and files, plus "Pop out participant videos", which
  starts Picture-in-Picture.
- **Picture-in-Picture** (`uj`): in Electron an `alwaysOnTop` window (`window.open(…, "alwaysOnTop=true")`, about
  400×400) with the call's video grid and the camera and microphone buttons; `1`/`2`/`h`/`o` work in it. Started from
  the controls bar or from Present.

Keyboard shortcuts of the web client (same date, enum `Ip`): `+`/`-` zoom, `1` camera, `2` microphone, `3`/`4`/`5`
available/away/focusing, `e` edit mode, `h` Home (`command destination` to `spawnHomes[uid]` on its Floor, else `join
{roomName, destination}`), `m` map window, `c` Chat panel, `g` Gallery, `?` (or `/`) the shortcuts window, `:` emoji panel,
`o` your room's Door, `f` find people, `z`/`y` undo/redo, `Esc` closes windows. The setting `keyboardShortcutsEnabled`
turns them off; `doubleClickToMove` switches walking between double and single click.

Walking with the keyboard (web client, `SpacePage-BqaQev5S.js`, read 2026-12-01): arrow keys and WASD send
`command {action: "north"|"south"|"east"|"west", isActive: true}` on key down (not on repeats) and the same with
`isActive: false` on key up; `command {action: "cancel"}` stops. The server moves the avatar and sends `entities`.

### Pointers and stamps on presentations (read 2026-12-01)

From `PresentationPointerOverlay-cR6FVYli.js` (downloaded read-only from `www.kumospace.com/assets/`),
`SpacePage-BqaQev5S.js` and `WebSocketProvider-BEBMJbmZ.js`; nothing was sent. Implemented in
`kumo_core::space::pointer`, its JSON pinned by `ops_match_the_web_client`.

| op (client) | data | when |
|---|---|---|
| `startScreenshare` / `stopScreenshare` | `{presenterId: <your census id>}` | your Present starts / stops |
| `joinScreenshare` / `leaveScreenshare` | `{presenterId}` | you open / close someone's presentation; `joinScreenshare` again when you turn your pointer on |
| `cursorPosition` | `{presenterId, x, y, emoji?, drawingColor?, isDrawing?}`; `x`, `y` fractions of the picture | mouse moves with your pointer on, throttled to 100 ms (20 ms while drawing, lodash `throttle` with a trailing call); `{presenterId}` alone (x, y undefined) when the mouse leaves or the window unloads |
| `stampEmoji` | `{presenterId, emoji, x, y, timestamp}`; `emoji` is emoji-picker-react's unified code (`1f44d`, `2764-fe0f`), the point 10 px up and left of the click | a click with an emoji pointer |

A pointer is a colour (default `#AFAFAF`, saved in `localStorage` `cursor/color`) or an emoji (`cursor/emoji`).
With a colour, pressing the mouse draws (`isDrawing: true` with `drawingColor`) until release; strokes are 3 px and
fade 4 s after the last one. The server sends `cursorPositionV2 [{presenterId, userId, cursorPositions: [{userId,
userName, x, y, emoji?, drawingColor?, isDrawing?}]}]` (the last sample is the pointer; the presenter's own and yours
are not drawn) and `stampEmoji {presenterId, userId, emoji, x, y, timestamp}`: a stamp lives 2 s, others' show from
300 ms to 1.3 s, yours at once. **Inferred:** the server sends pointers only to people who joined the presentation.

### Pinned users (read 2026-12-01)

Local only: the Redux `daily.pinnedUsers {[userId]: {isPinned, timestamp}}` (`toggleUserPinnedState`,
`clearPinnedUsers`, `permissions-a10tkaQQ.js`); nothing goes to the server. The grid's exact layout of pinned tiles
is in a chunk not read; Kumo shows them first, larger, in pin order.

### Recordings (read 2026-12-01)

`permissions-a10tkaQQ.js` (`daily/startRecording`, `daily/stopRecording`, `setRecordingStopped`), `SpacePage`,
`useDownloadRecording-ubiuOpGp.js`, `RecordingDownloadPage-Cx0gLrPc.js`, and daily-js 0.92.2's call machine:

- **Start** (Record in the dock; the feature `recording`, professional tier): daily-js `startRecording({width: 1920,
  height: 1080, fps: 30, layout, instanceId: <uuid>})`; `layout` = `{preset: "custom", participants: {video, audio}:
  <Daily session ids of the people in earshot>, composition_params: {mode: grid|single|pip, …}}`. The call machine
  sends the soup request `start-cloud-recording {joinToken: <meeting token>, width, height, fps, layout, instanceId}`.
- The SFU answers with soup notifications carrying `action`: `start-cloud-recording {recordingId, layout, startedBy
  (session id), instanceId}`, `stop-cloud-recording {instanceId}`, `cloud-recording-error {errorMsg, instanceId,
  recordingId}`. The starter then registers it: `POST /v1/recordings {id: recordingId, spaceName, roomId: <Floor>,
  recordingGroupId?}`. Others hear a sound and see "<name> started recording" when their session is in the layout.
- **Stop**: `stop-cloud-recording {instanceId}`; on the stop notification the owner sends `POST /v1/recordings/{id}/stop`.
- **List**: `GET /v1/recordings/spaces/{space}` → `[{id, status, startTimestamp (s), duration (s), roomId, firebaseUid,
  sharedWithFirebaseUids, recordingGroupId}]`; the tab shows `status == "finished"`, newest first, "Recordings are
  saved for 30 days". `GET /v1/recordings/{id}` one; **download** `GET /v1/recordings/{id}/accessLink?valid_for_secs=5`
  → `{accessLink}`; **share** `PUT /v1/recordings/{id}/share` (body not read; Kumo does not share). The page
  `/recordings/{id}` downloads through the same link.
- **Finished** (read 2026-12-21 from the chat store): once a recording is processed, the starter gets a Sendbird admin
  message (`ADMM`, no sender) in their notes channel (the DM with themselves): "Your recording has completed! Download it
  here: https://www.kumospace.com/recordings/{id}". Kumo opens that link, and the notification it makes of it, in
  Settings → Recordings (`kumospace://recordings/{id}`).

### Space privacy and invites (read 2026-12-01, `SettingsAndPrivacyPage-CQ48hv-G.js`, `BulkInvite-CKSPV4Wn.js`)

`privacySettings` in `PUT /v1/spaces/{space}`: `{type: public|registeredUsers|closed}`; `{type: "password", data:
{password}}` (at least 4 characters; left out to keep the old one); `{type: "emailDomain", data: {allowedDomains:
[<the admin's own email domain>]}}` (offered only when the admin's address is not a public mail service);
`{type: "guestList", data: {guestList: [emails]}}` (at most 2,000); `{type: "jwt", data: {issuerId, guestList}}` and
`{type: "saml", data: {providerId, guestList}}` only while the space already has them (Kumospace sets single
sign-on up; the list is who may bypass it). CSV invites: `POST /v1/userInvitations/bulk {emails, spaceName,
usedCsv: true}` from "a new line delimited list of email addresses" or a one-column spreadsheet.

### Invite links and guests (read 2026-12-01, `InvitePage-C30qwnmN.js`, `hooks-CoLBdeQ2.js`, `SpacePage`, `WebSocketProvider`)

`/invite/{id}`: `GET /v1/invitations/{id}` → `{id, spaceName, roomId?, zoneId?, expiresAt (ms)}`; expired: "This link
is no longer active." Otherwise the client opens `/{spaceName}?roomId&zoneId` and keeps the invitation:
`GET /v1/spaces/{space}` with the header `inviteToken: {id}`, the socket parameter `inviteToken`, and `inviteToken` in
every `join`. Signed-out visitors become Firebase anonymous users (`userType: anonymous`; `accounts:signUp` with no
credentials) and may pass `name` on the socket (`firstname`/`lastname` from the link). Guests have a time limit
(`timeLimit.remainingMs`, banner under 10 minutes; `guestTimeLimitReached`, `GUEST_TIME_LIMIT_REACHED`).

### Broadcasts' media (read 2026-12-01, again 2026-12-02)

`SpacePage` embeds AgoraRTC Web SDK 4.19.2 (`createClient({mode: "live", codec: "vp8"})`; the bundle's version string
is `v4.19.2-0-g791c0f00`). The Broadcast object from `broadcastStarted` carries `appId`, `channel` and `token`
(`broadcasts.broadcasts[id]` in the store, cleared with the space). The hook `jk(type)` runs one Agora client per
Broadcast type (`camera`, `screen`), for the first Broadcast of that type (`f_`):

- **Join** when that Broadcast exists, your census id is known (`users.censusSelf.id`) and you are on a Floor
  (`space.roomConfig`): `setClientRole("audience")`, then `join(appId, channel, token, censusSelf.id)`. The uid is the
  **census id, a string**, so the SDK first maps it to a uint uid (below).
- **Subscribe** on every `user-published` whose uid is not your census id, while it `hasAudio`/`hasVideo`;
  `user-unpublished` only drops the track from the hook's state (no unsubscribe).
- **Leave** when the Broadcast is gone or you are off a Floor: `leave()`, `setClientRole("audience")`.
- **Volume** (`Nk`): every remote audio track of both clients gets `setVolume(soundEnabled ? volume : 0)`, `volume`
  being the window's slider (0–100, default 100). A presenter's own camera audio track gets 100 or 0 the same way.
- **Presenting**: `startBroadcast` sends `startBroadcast {type, range}` on the office socket; once its own Broadcast
  arrives, the client switches to `setClientRole("host")` and publishes its tracks; `endBroadcast {broadcastId}`
  ends it. Broadcasting from Present starts the camera Broadcast with the microphone and camera (360×360) and, when
  you share your screen, a `screen` Broadcast on the other client whose tracks are `createCustomVideoTrack` /
  `createCustomAudioTrack` over Daily's screen-share tracks (a video file uses its `captureStream()`): to viewers it
  is just another channel. Kumo does not present (the seam: `agora-audience` would need `set_client_role` and
  `publish`, the SDK's `publish {state: "offer", ortc, mode, extend, twcc, rtx}`).

Kumo watches them natively with its own client (`core/libs/agora-audience`, ADR 0003, 0005), whose protocol follows.

### Agora audience protocol (read 2026-12-02 from AgoraRTC 4.19.2; nothing sent)

Derived from the SDK (`agora-rtc-sdk-ng@4.19.2`, `AgoraRTC_N-production.js` and its ESM build, the same code as in
`SpacePage`). **Verified** below means read in the SDK's code and reproduced by `agora-audience`'s offline tests (a fake
access point and gateway, and libwebrtc accepting every description); **nothing has been checked against Agora's
servers**: no request went to Agora. **Inferred** marks what the code leaves open.

1. **String uid → uint uid** (`xR`/`getUserAccount`): `POST https://sua-ap-web-1.agora.io/api/v1?action=stringuid`
   (then `sua-web-2.ap.sd-rtn.com`, `sua-ap-web-3.agora.io`), headers `X-Packet-Service-Type: 0`,
   `X-Packet-URI: 72`, JSON `{sid, opid: 10, appid, string_uid}` → `{code: 0, uid}` with `0 < uid < 2^32`. `sid` is a
   session id: 32 random uppercase hex digits.
2. **Choose server** (`PR` + `jR`/`AR`): `POST https://webrtc2-ap-web-1.agora.io/api/v2/transpond/webrtc?v=2` (raced
   with `webrtc2-2.ap.sd-rtn.com`; backups `webrtc2-ap-web-3.agora.io`, `webrtc2-4.ap.sd-rtn.com` after 1 s), a
   `multipart/form-data` body with one field `request`:
   `{appid, client_ts, opid: <random>, sid, request_bodies: [{uri: 22, buffer: {cname: channel,
   detail: {6: string uid, 11: "CN,GLOBAL", 22: "CN,GLOBAL"}, key: token, service_ids: [11, 26], uid}}]}`
   (11 choose server, 26 the cloud-proxy fallback; the area is `AREAS` = `CHINA,GLOBAL` mapped). The answer's
   `response_body[]` entry whose `buffer.flag` is 4096 holds `{code, uid, cid, cname, cert, detail, edges_services:
   [{ip, port} | {domain_prefix, port}]}`; `detail[18]` lists IPv6 addresses (`;`-separated), `detail[8]` the vid.
3. **Gateway**: `wss://<ip with dashes>.edge.agora.io:<port>` (edges alternate `edge.agora.io`/`edge.sd-rtn.com`;
   each URL is also tried under the other domain). Text frames of JSON: request `{"_id": <6 hex>, "_type", "_message"}`,
   answer `{"_id", "_result": "success" | …, "_message"}`, event `{"_type", "_message"}`. Errors carry
   `error_code`/`code` and `error_str`.
4. **One PeerConnection, opened first** (`P2PConnection.establish`): two recvonly transceivers (video, then audio),
   `createOffer`; its ICE ufrag/pwd and fingerprints go into the join. RTP capabilities are the SDK's own SDP
   objects (`{payloadType, rtpMap: {encodingName, clockRate, encodingParameters?}, rtcpFeedbacks: [{type,
   parameter?}], fmtp?: {parameters}}`, extensions `{entry, extensionName}`) split into `send`/`recv`/`sendrecv`,
   without RTX and video FEC, H.264 baseline (`42001f`) first.
5. **`join_v3`** (`getJoinMessage`): `{p2p_id: 1, session_id, app_id, channel_key: token, channel_name,
   sdk_version: "4.19.2", browser: navigator.userAgent, process_id: "process-<uuid-ish>", mode: "live",
   codec: "vp8", role: "audience", has_changed_gateway: false, ap_response: <the choose-server buffer without
   edges, plus ticket: cert>, extend: "", details: {6: string uid}, features: {rejoin: true},
   attributes: {userAttributes: {enablePublishedUserList: true, maxSubscription: 50, …}}, join_ts, string_uid,
   ortc: {iceParameters: {iceUfrag, icePwd}, dtlsParameters: {fingerprints: [{hashFunction, fingerprint}]},
   rtpCapabilities: {send, recv, sendrecv}, version: "2"}}`. The answer has `uid`, `rejoin_token` and
   `ortc: {iceParameters: {iceUfrag, icePwd, candidates}, dtlsParameters: {fingerprints: [{algorithm,
   fingerprint}], role}, rtpCapabilities, cname}`. Join refusals the SDK quits on: 2003, 2012, 2027, licence
   codes; token errors are 109/110/118–120 **(inferred: what Kumo gives up on)**.
6. **The gateway never sends SDP**: the client writes the gateway's description itself (`RemoteSDP`):
   `s=AgoraGateway`, `a=ice-lite`, BUNDLE, `a=setup` from the DTLS role (`server` → `passive`), one candidate
   `udpcandidate 1 udp 2103266323 <edge ip> <edge port> typ host` (the edge's address from the access point, same
   port as the socket; the answer's candidates only without one), and sendonly video (mid 0) and audio (mid 1) with
   the gateway's `send` codecs (Opus forced to stereo). Our offer (Opus stereo too) is set as local, that as the
   answer.
7. **Publishers**: `on_user_online {uid, uint_id}`, `on_add_video_stream`/`on_add_audio_stream {uid, uint_id,
   ssrcId, rtxSsrcId?, cname?, ortc?}`, `on_published_user_list {users: [{stream_id, string_id, stream_type (bits:
   1 audio, 2 low video, 4 video), audio_ssrc, video_ssrc, video_rtx}]}`, `mute_audio`/`unmute_*`,
   `enable_local_*`/`disable_local_*`, `on_remove_stream {uid}`, `on_user_offline {uid, reason}`. With string uids
   the events' `uid` is the publisher's string uid (their census id in Kumospace) **(inferred from the SDK's
   "StringUID is Mixed with UintUID" check)**.
8. **Subscribe**: the client first adds the publisher's SSRC to the gateway's description (reusing an idle
   section of that kind, else a new mid, recycling a closed section, even of the other kind) with `a=ssrc` lines
   `label`, `mslabel` (the uint id), `msid`, `cname`; sets it as a remote **offer** and answers it; then requests
   `subscribe {stream_id: uid, stream_type: "audio"|"video", mode: "live", codec: "vp8", p2p_id: 1, twcc: false,
   rtx: false, extend: "", ssrcId}`. A mute changes nothing on the connection.
9. **Unsubscribe** (on `on_remove_stream`): the sections lose their SSRCs (mid 0 stays open, others close with
   port 0), offer/answer again, then `unsubscribe {p2p_id: 1, ortc: [{stream_type, ssrcId}], stream_id}`.
10. **Keepalive**: once joined, `ping` (no `_message`) every 3 s and `ping_back {pingpongElapse: ms}` after each
    answer; 10 unanswered pings with 10 s of silence mean the connection is lost. The SDK also asks
    `traffic_stats` every 3 s (Kumo does not). Token: `on_token_privilege_will_expire` (Kumospace does not renew),
    `on_token_privilege_did_expire` ends the session. **Leave**: `leave` (no `_message`), waited for at most 3 s,
    then the socket closes. A lost socket is joined again from step 1 (the SDK first tries `rejoin_v3` with the
    `rejoin_token` on the same PeerConnection; Kumo does not).

Where Kumo differs: it offers its capabilities from the PeerConnection it uses (Chrome numbers header extensions
alike in every PeerConnection, LiveKit's libwebrtc does not, and a reassigned id fails the answer), with identical
send and receive sets; it skips the cloud-proxy/TURN fallback (service 26), the config-distribute and event-report
requests, `traffic_stats` and `rejoin_v3`; `browser` is `Kumo/<version> (<os>; libwebrtc) AgoraWebSDK-compatible/4.19.2`
rather than a browser's user agent. It joins again with pauses of 1, 2, 4… 30 s, at most 8 joins in a row; a session
counts as working (the count starts over) only after 30 s, and libwebrtc refusing the gateway's description twice in a
row ends it. A refused or unanswered `subscribe` is asked again at most three times, 5, 10 and 15 s later (the SDK
retries once). Gateway strings that would break the description (spaces, CR/LF) are left out, and a publisher whose
uid cannot be an `mslabel` is not subscribed to. On leave, the tracks and the PeerConnection go first, then `leave`.

### The Floor over the web protocol (verified 2026-12-01, `WebSocketProvider-BEBMJbmZ.js`, `SpacePage-BqaQev5S.js`)

The web client connects without a `platform` query parameter and receives the Floor's layout, which mobile does not:

- `config` is the space config; `rooms` lists the Floors: `{id, displayName, width, height, audioRange (number or
  "room"), backgroundType: "singleTile", backgroundData: {width, height, tileUrl}, features: {zoom, pan,
  pathfinding, map, fog}, thumbnails, capacity, privacySettings}`.
- `zones` (first frame replaces, later ones are deltas): `{created: {[id]: zone}, updated: {...}, deleted: {[id]:
  true}}`. A zone: `{id, x, y, width, height, displayName, type: office|conferenceRoom|…, status: open|closed,
  muteOnEnter, backgroundType, backgroundData, wallSegments: [{id, x, y, width, height, imgWidth?, imgHeight?,
  textureUrl, orientation: 0|90|180|270|"corner", order, behavior: {type: none|door, disableCollision?}}]}`. Wall
  coordinates are relative to the zone.
- `furniture`: `{furniture: [{id, stockFurnitureId, title, x, y, width, height, imgWidth, imgHeight, imageUrl,
  rotation, allowedRotations, elevation, zoneId, behavior: {type, data?}}]}`. `imageUrl` already points at the
  rotated sprite (`…/90.png`). `behavior.type` seen: `none, customText ({text, …}), customImage ({imageUrl, …}),
  pictureFrame, stickyNote, drink, instrument, soundEffect, chess, broadcast, kiosk` (kiosks are hidden from
  non-hosts).
- A `pictureFrame`'s `imageUrl` is the empty frame (e.g. `custom/photo-frame-04/0.png`, "Picture Frame (16:9)",
  `width × height` 310 × 190, sprite 320 × 320). The picture put up is `behavior.data.imageUrl` (the catalog sets it
  to the frame's own sprite until one is put up) with `data.left`/`data.top` (30/30 for that frame): the web client
  draws it over the frame, centred on `x, y`, stretched to `width − left` × `height − top`, only when it differs from
  the frame's `imageUrl` (`SpacePage-B_NXEFnL.js`, the `pictureFrame` furniture class, and `GET /v1/stockFurniture`,
  read 2026-12-07). **Kumo does the same**, for `https://` pictures only, with negative `left`/`top` taken as 0.
- `entities`: users on this Floor with `x, y` (world pixels), `zoneId` (absent in the common area), `roomName` (the
  Floor), `avatarUrl`, `userStatus`, `emoji`, `drink`, `handRaisedTimestamp`, `platform`, `networkThreshold`.
- Drawing (Phaser): sprites are centred on `(x, y)` at `imgWidth × imgHeight`; depth is
  `floor(floorHeight · elevation + y + height / 2)`; wall segments draw at `zone + segment` with elevation 5 (corners
  one above).

The desktop app keeps its state in a Redux store reachable from the React root
(`__reactContainer$…` fiber → `memoizedProps.store`): `users.censusMap`, `users.usersMap` (entities on the current
floor with `x, y`), `users.userSelf`, `space.zones` (rects on the current floor), `space.roomConfig.room`
(`width, height`), `space.spaceConfig.rooms` (floors), `daily.mediaEnabledState`, `daily.call` (the Daily call object).
`kumo-relay` uses this over CDP to mirror nudges and to drive the desktop avatar from the phone, and `window.__kumo.nearby()` reads `chat.session.messages` for the phone's Nearby Chat.

### Build mode, furniture apps and fog (web client, read 2026-12-01)

Read from `SpacePage-BqaQev5S.js` and `WebSocketProvider-BEBMJbmZ.js` (downloaded read-only from the desktop app over
DevTools). Checked against the real service on 2026-12-25 with a member's token on a test Floor: `POST …/furniture/`
answers `201 {id}`; `PUT …/furniture/{id}` with `{stockFurnitureId}`, `{elevation}`, `{rotation}` and `{x, y}` and the
`DELETE` each answer `204` with no body. Rooms, walls and flooring (Floor managers) have not been sent to the real
service yet: they run against the offline demo, which plays the server, and send what the web client sends. Build-mode edits are REST calls (the client token as for every `/v1` call); the server then sends everyone on
the Floor fresh `furniture` / `zones` frames. `{floor}` is the Floor id (`roomConfig.room.id`).

| What | Request |
|---|---|
| Catalogs | `GET /v1/stockFurniture`, `GET /v1/stockFurnitureVariantGroups`, `GET /v1/zoneTemplates`, `GET /v1/stockWalls`, `GET /v1/stockBackgrounds` (the web client adds `includeDraft=true` for Kumospace staff only; Kumo never does and drops `isDraft` items). Paged like other lists (`next` from `metadata.next`). Checked 2026-12-25: the first two take `limit=200` (935 items, 106 groups); the other three refuse any `limit` over 30 (`400`), so Kumo sends none and gets 30 a page |
| Place furniture | `POST /v1/spaces/{space}/rooms/{floor}/furniture/ {x, y, stockFurnitureId, rotation}` (trailing slash as sent); answers the new item with its `id` |
| Move / rotate / change furniture | `PUT …/furniture/{id}` with only the changed fields: `{x, y}`, `{rotation}`, `{stockFurnitureId}` (another variant), `{behavior}` |
| Delete furniture | `DELETE …/furniture/{id}` |
| Undo / redo | the web client's `editHistory` slice keeps `{action: create\|update\|delete, furnitureId, undo, redo}`; undo of a delete re-creates the item with `POST` and renames the history to the new id. Furniture only: rooms have no undo |
| New room | `POST …/zones {x, y, stockZoneId, orientation}` from a room template (centred on the click) |
| Move / resize / edit a room | `PUT …/zones/{id}` with `{x, y, moveFurnitureWithZone}` (the "move furniture with room" setting, on by default), `{x, y, width, height}`, or the settings form `{displayName, type, muteOnEnter, editorIds}`; `{stockBackgroundId}` sets its floor |
| Delete a room | `DELETE …/zones/{id}`, with `?deleteFurniture=true` to take its furniture too |
| Wall or Door | `PUT …/zones/{zone}/walls/{segment} {stockWallId}` puts a catalog wall or Door on one wall segment |

The catalog (read 2026-12-25 from `GET` answers and `SpacePage-D2Ho3U-E.js`, `hooks-BhJLNW3N.js`):

- `stockFurniture` items carry `category` (`seating`, `tables`, `decor`, `plants`, `ground`, `rugs`, `activities`,
  `seasonal`, `custom`: the drawer's accordion order), `tags`, `elevation` (0–10, the layer), `width × height` (the
  footprint) and `imageUrls[rotation] {url, imgWidth, imgHeight[, width, height]}`. There is no `allowedRotations`:
  the client turns through `imageUrls`' keys (`getNextRotation`). `releasedAt` within 30 days puts an item in
  "Latest Arrivals" (closed by default; closing it records `lastClosedNewFurniture`, items after that get "NEW").
- Colours are separate items: `stockFurnitureVariantGroups` `{id, title, category, type: color|generic, isDeleted,
  variants: [{stockFurnitureId, name, colors: ["#RRGGBB", …]}]}`, and each item names its `variantGroupId`. The
  drawer shows one tile per group (its first variant) with a dot per variant (two colours make a split dot);
  changing a placed item's colour is `PUT …/furniture/{id} {stockFurnitureId}`.
- Search: chips of `startCase(tag)`, "Interactive" (a behaviour other than `none` / `customImage` /
  `pictureFrame`, which also gets the "Action" badge; `drink` gets "Drink", `staticMusic` "Music") and titles.
- Flooring: `stockBackgrounds` `{id, title, thumbnailUrl, data: {tileUrl, width, height}}`; "none" is
  `zfspl96mg7EZlq3fzCxK`, listed first. A room's: `PUT …/zones/{id} {stockBackgroundId}`; the Floor's outside rooms:
  `PUT /v1/spaces/{space}/rooms/{floor} {stockBackgroundId}`.
- The web client's own calls (`SpacePage-D2Ho3U-E.js`): a room's flooring `BH(space, floor, zone,
  {stockBackgroundId})`; outside rooms, only when `canManageRoom()`, `LH(space, floor, {stockBackgroundId})` =
  `PUT /v1/spaces/{space}/rooms/{floor}` with that one field, no confirmation and no undo. A room in hand is
  `POST`ed wherever it is dropped: the overlap only tints it, and the server's error is shown.
- Placing: the item in hand follows the pointer in its colours, red (alpha .5) where it may not go, hidden off the
  Floor ("Furniture cannot be added out of bounds"); `R` turns it ("This Furniture cannot be rotated." when it has
  one picture), Shift+click places another, Esc puts it back. "Snap Furniture to grid" snaps to 20 px; "Move
  Furniture with Room" is for Floor managers. A room in hand turns with `R` and is tinted `#E53837` over another
  room, `#CEFFC2` touching one.
- Hovering placed furniture shows its buttons: Clone (top left), Raise / Lower (`{elevation}` ± 1, top and bottom
  middle; not on pictures and GIFs you size yourself), turn left / right (middle), Settings (centre), a black Delete
  on the top right corner, and its colour dots underneath.

**Kumo** does the same (2026-12-25), and also keeps what you placed lately ("Recent"), a tooltip on each
tile (title, size, colours), Delete / ⌘D / arrow keys on the selected item, and the drawer on either side.

Who may edit (`hooks-f_NwUCxq.js`, read 2026-12-05): the map's chair button "Customize Floor layout" (key E) is
enabled for members and above (guests see it disabled: "This feature is only available to Members of this Space").
For one area (`Lr`): Floor managers and above anywhere; a member in a room whose `editorIds` (only those still in the
space's `userRoles` and not banned) list them; in a room with no such editors, or the common area, unless the Floor's
`disableMemberEditing` ("Restrict Floor editing") is on. For a piece of furniture's footprint (`Rr`/`zr`, `width ×
height` around `x, y`): a room counts when the footprint lies across nearly its width (more than `width − 100`) with
its top inside the room and its bottom less than 240 below it; the footprint is allowed when it reaches the common
area and that is editable, or when one of its rooms is. **Kumo follows these rules; rooms, walls and sound settings
stay with Floor managers and above.**

**Furniture apps.** A click on furniture runs its `behavior.type`'s handler (corrected 2026-12-02 from the same
bundle: the Phaser furniture class sends `interactFurniture {furnitureId, roomId: <Floor>}` on a click only for the
types the activity line names, `eh`: `chess`, `crossword`, `horsepaste` (Codenames), `jstris`; a `soundEffect`'s own
handler sends it as its whole action. The `Jm` set (`none`, `customImage`, `pictureFrame`) only decides which catalog
items get the "Action" icon). The server plays a sound effect to the people near it (see below) and answers `error
NOT_IN_FURNITURE_RANGE` when you are too far away. Trays (`drink`) send `fillDrink` instead (below). `link` opens
`behavior.data.url`; `customImage` / `pictureFrame` open `data.href` when there is one; `customText` and `stickyNote`
hold `data.text`; `kiosk` (`data.tutorial`) is shown to hosts only; `staticMusic` plays by itself (below) and takes no
clicks; games and players (chess, Tetris, whiteboards, YouTube, …) are embedded pages. A window's "Share Nearby" sends
`pushApp {furnitureId, roomId}`; the people near you get `openApp {furnitureId}` and their client opens that
furniture's window. **Kumo:** links open in the browser, pictures, texts, notes and kiosks in a card, sound effects go
to the server, trays fill your hand, music plays near it, embedded games are not built in (their link opens when they
have one).

### Furniture sounds, drinks and music (web client, read 2026-12-02)

Read from `SpacePage-BqaQev5S.js`, `WebSocketProvider-BEBMJbmZ.js` and `SharedSettingsModal-BefivC9k.js` (dumped
read-only from the desktop app over DevTools), plus the CSS rules and the current Floor's furniture read from the
page; nothing was clicked or sent.

- **Sound effects** (`soundEffect`, e.g. Cat `{url: …/audio/cat.mp3, audioRange: "nearby", action: "playSound"}`,
  Applause, Turkey; `action` may also be `showConfetti` or `none`). The click sends `interactFurniture`; the server
  sends `playSound` to the people in range **(inferred: the web client has no other code that plays `data.url`; Kumo's
  demo sends `{notificationType: "other", url}`)**.
- **`playSound`** (`{notificationType, url?, id?, overrideMute?}`): played if that kind is wanted (`playSoundWhen…`
  settings: `doorKnock`, `nudge`, `doorOpen`/`doorClose`, `emoji`; any other kind always). A nudge, knock or Door
  plays the client's own file; every other kind plays `url`. The player (`aF`): nothing while your `soundEnabled` is
  false unless `overrideMute`; nothing while a sound with the same `id` still plays; else Howler at volume **0.2**,
  once. No range or fall-off in the client: who hears it is the server's choice.
- **Trays** (`drink`, `data.allowedDrinks`, e.g. `["coffee"]`, `["beer","margarita","redWine","whiskey"]`, `["boba"]`).
  A click picks at random one of `allowedDrinks` other than the one in your hand and sends `fillDrink {drinkType}`
  (no `interactFurniture`). The client itself plays `…/audio/drink-pour-02.mp3` (`champagne.mp3` for champagne;
  nothing for food) through the same player, with the furniture's id. Known types: drinks `beer, boba, champagne,
  coffee, cola, juice, margarita, redWine, water, whiskey`; food `cookieMitten, cookieStar, cookieTree, cupcakeBlue,
  cupcakeGreen, cupcakePink, cupcakeRed, donutBlue, donutChocolate, donutGlazed, donutStrawberry, hawaiianPizza,
  pepperoniPizza, plainPizza, supremePizza, veggiePizza`.
- **The drink in hand**: the entity's `drink` is `{type, remaining}` (`remaining` 1 → 0) or `null`. The avatar draws it
  at its bottom left (`position: absolute; left: -5px; bottom: 18px; transform: translate(-25%)` on the 160 px
  avatar): drinks as inline SVG glasses whose liquid is clipped to `remaining` of their height; food as one of six
  PNG stages (`/assets/01-….png` … `06-….png`, stage `round((1 − remaining) · 5)`). There is no other animation.
  Your own drink is clickable (`cursor: pointer`): each click sends `consumeItem` (no data). The server lowers
  `remaining` and clears `drink` at the end **(inferred: the step is presumably 0.2, from the six food stages)**.
- **Music** (`staticMusic`, `data: {url, audioRange: "nearby"|"room", randomizeStart?, genre?}`): every such item on
  the Floor is mounted and plays by itself. The volume (`zZ`) is 1 for `"room"`, and for `"nearby"` 1 while you are
  near it (`kh`: in the same room as it; or both in the common area and within **560 px** of its footprint,
  `max(|dx| − w/2, 0)`, `max(|dy| − h/2, 0)`); otherwise 0, and 0 while `soundEnabled` is false. Without an
  `audioRange` it stays silent. At volume > 0 a Howl starts (`loop: true`, at a random point when `randomizeStart`)
  at `volumeModifier · 1`: 0.2, or the track's own in the `genre` lists (`piano`, `dance`, `stereo`, e.g.
  `moonlight1.mp3` 0.5, `music_01_sanctuary.mp3` 0.4); at 0 it is stopped and unloaded. So it cuts in and out at the
  edge of the range, with no fall-off. The `stereo` list has ambient tracks (`ambient_01_thunder.mp3` …
  `ambient_05_birds.mp3`, `wind_wheat_field.mp3`). No campfire file is in the bundle: a campfire is presumably
  `staticMusic` furniture whose `url` comes from its catalog item **(inferred; none was on the Floor read)**. The web
  client has no setting for these sounds besides sound off.

**Kumo** plays them the same way: `playSound` links at Kumo's sound volume (20 % = the web client's 0.2), with the
same id and sound-off rules; the pour on a tray click; music near you looped at the web client's volume scaled by
Kumo's (so the default matches), fading over 0.8 s instead of cutting. Links are fetched only over https from public
hosts (the picture rules) and kept by link. Settings → Sounds has "Sound effects" and "Ambient sounds" (both on) under
"Play sounds". Food is drawn with the web client's pictures (fetched from those `/assets/` links), drinks as Kumo's
own glasses in the same manner (the web client's are drawings inside its code), at the same spot and size, the liquid
at `remaining`; a new one fades in over 0.18 s, a sip has no animation, and a click on your own sends `consumeItem`.

**Fog.** When the Floor's `features.fog` is on (and the "show range" setting), the scene's fog manager covers what
you cannot hear with black at 30 %: in a room, everything outside it (the room cut at the Floor's edge); in the
common area with a numeric `audioRange`, everything outside the circle of that radius around you, and every room; with
`audioRange: "room"`, every room. In build mode the fog instead dims the rooms you may not edit (none for admins).
A change of mode, room or range crossfades: the old fog tweens its alpha to 0 and the new one from 0 to 1, both over
250 ms `Sine.InOut`; within one mode (the circle following you) it is redrawn at once. The circle's edge is hard.

### Hover, Doors, cursors, GIFs and sound effect settings (web client, read 2026-12-02)

Read from `SpacePage-BqaQev5S.js` and the live page's CSS and DOM; nothing was clicked or sent.

- **Hover on furniture.** Phaser furniture with input (`chess, instrument, drink, jstris, horsepaste, soundEffect`)
  shows a Graphics over its footprint: white fill at 0.4, 4 px white stroke, 12 px corners, above furniture and
  under avatars, shown and hidden at once (hidden in build mode). DOM furniture (links, texts, pictures with a
  link, …) gets the same look from CSS, its background fading in over `0.1s ease-in-out`. No glow, FX or tint.
  When furniture comes into range the same overlay pulses once (alpha 0 → 1 → 0, 500 ms `Sine.Out`, yoyo).
- **Doors** draw only their wall segment's `textureUrl`: no icon, open or closed. On hover a white-tinted copy of
  the Door sprite flashes (alpha 0 → 0.5 → 0, 500 ms `Sine.Out`, yoyo), not again while it runs; the same flash
  when you come near a Door of your room. Doors have `cursor: pointer`.
- **Cursors:** the arrow over the floor; `grabbing` while panning; `pointer` over furniture with input, Doors,
  avatars and your own drink; in build mode `pointer` with a catalog item in hand and `move` over furniture. No
  crosshair on the map.
- **GIFs** (`giphy`, and `customImage` except `.jpg/.jpeg/.png` on `assets.kumospace.com`) are DOM `<img>`
  elements the browser animates; the client has no frame or delay handling.
- **Sound effect settings.** A right-click on `soundEffect` furniture (outside build mode) opens a modal titled
  with the furniture's title: "What should happen when this Furniture is clicked?" — "Play sound" (`playSound`),
  "Show confetti" (`showConfetti`), "Do nothing" (`none`), default `data.action ?? "playSound"`; and, for
  `playSound` only, "Who should hear this sound effect when played?" — " Only those nearby" (`nearby`) and
  "Everyone on the current Floor" (`room`). Cancel / Save; Save sends `PUT …/furniture/{id}
  {behavior: {...behavior, data: {audioRange, action}}}` (so without `url`). The client checks no permission
  (**inferred:** the server does). **Kumo** offers it to those who may use build mode and keeps the rest of `data`
  in the body.

### Ops the client HANDLES (`useHandleWebSocketMessages`, L1725475–1725640)
| op | Handling |
|---|---|
| `error` | `setError(data)`. `data = {code, message}`. If code ∈ {`ZONE_CLOSED`, `ROOM_PASSWORD_REQUIRED`} it is handled specially (teleporter/password prompt), otherwise a toast shows `data.message`. Codes (L434610–434640): `DISALLOWED, DOES_NOT_EXIST, EMAIL_DOMAIN, FULL_CAPACITY, ROOM_CLOSED, ROOM_PASSWORD_REQUIRED, ROOM_PASSWORD_INCORRECT, MUST_BE_IN_ZONE, NOT_IN_FURNITURE_RANGE, NO_PATH_FOUND, ZONE_CLOSED, GUEST_TIME_LIMIT_REACHED, USER_CANNOT_BE_REMOVED` |
| `config` | `setSpace(data)` → `state.webSocket.space`. Fields read elsewhere: `space.uid` (useSpaceUid L398983), `space.name` (useSpaceConfig L397899), plus subscription tier (useIsFreeSpace L399045) |
| `room` | `{roomName, dailyToken, dailyUrl}`. Runs `leftRoom()`, then if a room is present `setDailyCredentials({token: dailyToken, url: dailyUrl})` and `markTeleportArrival(roomName)` (L1725595–1725625) |
| `guestTimeLimitReached` | `leftRoom()` |
| `census` | `updateCensus(data)`. `data` is an object `{[id]: user | null}`: entries with a value are upserted, null/absent values are removed (L755720–755797). Census user fields: `firebaseUid, name, avatarUrl, userStatus.availability, zoneId, roomName` (L1488600–1488620) |
| `entities` | `updateEntities(data)`. `data` is an array of entities `{id, type, isDeleted?, self?, zoneId, roomName,...}`. Deleted ones are removed (also from census); the entity with `self:true` and `type==='user'` becomes `state.self` (L755798–755883) |
| `spaceZones` | `updateRooms(data)`. Same `{[zoneId]: zone|null}` upsert/delete logic, rooms keyed by `zoneId` (L755897, adapter selectId L749840). Zone fields used: `zoneId, floorId, status` (`ZoneStatus.open`) |
| `hostMute` | emits local event `hostMuted` |
| `playSound` | (web client) `{notificationType, url?, …}`. `notificationType` ∈ `doorKnock, nudge, doorOpen, doorClose, emoji, other`; a nudge and a door knock arrive this way. The nudge sound carries no sender; the sender of a nudge comes only in `notification` `nudge` `{senderId}`, so Kumowatch alerts on that frame and ignores the nudge sound. For other sounds the core tries `senderId`, `fromUserId`, `sourceUserId`, `userId`, `firebaseUid` |
| `userSettings` | `setChatSettings(data.chat.channel)` |
| `notification` | `useHandleWSNotification` (L1725660–1725720). If `data.type==='chat'` and `data.senderId !== selfId`, it plays a sound and runs `addSessionMessage({id: uuidv4(), ...data, timestamp: Date.now(), unread: true})` |
| `broadcastStarted` | (web client) `data` is the Broadcast `{id, type: "camera"\|"screen", hostUserId, presenterIds?, range?, …}`. `hostUserId` is a census key (same key space as `senderId` / `fromUserId`); the web client names the host with `censusMap[hostUserId].name` |
| `broadcastEnded` | (web client) `data: {broadcastId}` |

`notification` payloads by `data.type` (web client):
- `chat`: `{range, senderId, message, …}`, a session chat message. `range` ∈ `user, nearby, room, space, custom, groupDm`. Public Chat is `range == "space"`; Nearby Chat is `range == "nearby"` (Kumowatch also treats `"room"` as Nearby).
- `private`: `{senderId, recipientId, message, …}`, a private session message to `recipientId`.
- `doorKnock`: `{senderId, …}`. The same Knock usually also arrives as `playSound {notificationType: "doorKnock"}`; Kumowatch keeps one Alert per sender within 5 s.
- `enter`: `{message: "<name> joined the Floor"}` (see §5). No sender id; Kumowatch makes it a Floor entry Alert unless the message starts with the user's own name.

Kumowatch ignores Broadcasts and session messages whose sender is the user, by the self entity id or by any census entry with the user's Firebase uid (the same user on another device).

Viewing a Broadcast needs no action: the desktop client shows a draggable overlay headed **"Broadcasting now"** (camera) or **"Presenting now"** (screen) as soon as the Broadcast's video tracks reach it (`SpacePage-BfLB7cqw.js`, read 2026-11-17). The Relay treats that overlay as "already watching": when it appears within 4 s of `broadcastStarted` and the user is Available or Focusing, no Broadcast Alert is sent.

Terminology: the self entity's `zoneId` is the room and `roomName` is the floor (`useSelfLocation` → `{roomId: zoneId, floorId: roomName}`, L398837).


### Web/desktop client: every handled op (live bundle `WebSocketProvider-CYYCyQ0j.js`, read 2026-11-17)

Read from the desktop app over CDP (`.claude/skills/kumospace-devtools`, `kumo-cdp.mjs ops` / `grep`). These are the fields the
handler *uses*; the server may send more.

| op | `data` (fields read) | handling |
|---|---|---|
| `error` | `{code, message}` | `GUEST_TIME_LIMIT_REACHED` opens the guest modal; otherwise a toast with `message` |
| `config` | space config | stored as the space |
| `room` | `{roomName, dailyToken?, dailyUrl?}` | sets the Daily credentials when both are present; an empty `roomName` means left the room |
| `guestTimeLimitReached` | none | leaves the room |
| `refreshDailyToken` | `{dailyToken, dailyUrl}` | replaces the Daily credentials |
| `furniture` | `{furniture: [{id, behavior: {type}, …}]}` | keyed by `id`; `kiosk` items are hidden for non-hosts |
| `entities` | `[{id, type, x, y, zoneId, roomName, self?, isDeleted?, …}]` | users on this Floor; the first one marks the socket ready for user updates |
| `zones` | `{created: {...}, updated: {...}}` | the web client's name for mobile's `spaceZones` |
| `census` | `{[censusId]: user \| null}` | first frame replaces, later frames upsert or delete |
| `userProfiles` / `updateUserProfile` | profiles | stored |
| `notification` | see the types below | |
| `broadcastStarted` / `broadcastEnded` | Broadcast object / `{broadcastId}` | see above |
| `openApp` | `{furnitureId}` | someone near you shared a furniture app (`pushApp`); opens its window |
| `hostMute` | none | local "host muted you" event |
| `playSound` | `{notificationType, url?, id?, overrideMute?}` | plays it if that sound type is enabled; furniture sound effects come this way (see "Furniture sounds, drinks and music") |
| `cursorPositionV2` | cursor positions | shared cursors (frequent) |
| `stampEmoji` | stamp | emoji stamp on the map |
| `leaveSpace` | none | navigates to `/profile` (you were removed from the space) |
| `sharedCalendar` | calendar data | stored |
| `startMeeting` / `endMeeting` | `{startTime}` / none | meeting mode on or off |
| `templateUpdated` | `{updaterName, self, floorName}` | "Floor template updated" banner |
| `userSettings` | `{chat: {channel}}` | chat settings |
| `confetti` | none | confetti animation |

`notification` types (`data.type`):

| type | fields read | handling |
|---|---|---|
| `enter` | `{message}` | toast ("<name> joined the Floor") and a sound |
| `leave` | `{message}` | toast |
| `config`, `social` | `{message, shouldPushNotify?}` | toast, except messages containing "nudged you" or "knocked on the door" (those come as `nudge` and `doorKnock` too); `shouldPushNotify` raises an OS notification |
| `chat`, `private` | `{senderId, recipientId?, range?, message}` | session chat (see above) |
| `doorKnock` | `{senderId, roomId, zoneId, wallSegmentId, userName}` | knock prompt "<name> knocked on the Door" with Message and Open Door; "You knocked on the Door" when the sender is you. `roomId` is the Floor |
| `requestFollow` | `{requesterId}` | "<name> requested you to follow", with Message and Follow (`command followUser {userId: requesterId}`) |
| `nudge` | `{senderId}` | nudge prompt. A nudge can therefore arrive as `notification.nudge`, as `playSound {notificationType:"nudge"}` and as a `social` message |
| `meetingDurationWarning` | `{endTime, zoneId}` | meeting-ends-soon prompt |

Client op enum in this bundle: `chat, privateMessage, startBroadcast, endBroadcast, pushApp, setUserStatus,
setNetworkThreshold, setCensusCalendarEvent, setCurrentCalendarEvent, startGalleryView, endGalleryView,
refreshDailyToken, startScreenshare, stopScreenshare, joinScreenshare, leaveScreenshare, cursorPosition, stampEmoji,
updateUser, updateUserProfile, userProfiles, handlePendingAccessRequest, startMeeting, stopTranscribing, endMeeting,
transcribeRawAudioData, uploadSelfCalendar, deafenSelf, floorEntryUpdated, userSettings`. `startBroadcast` sends
`{type: "camera"|"screen", range}`; `endBroadcast` sends `{broadcastId}`.

Other sockets on the same page: Sendbird frames are `CMD{json}` text (`MESG`, `READ`, `TPST`, `SYEV`, `PING`, …), and Daily
signalling frames are `{"msgStr": "sig-…", "msgData": …}`.
---

## 4. Sendbird

- App id `CA71E01B-3C4B-4311-A953-B3904C6D7AD9`. Hosts are the SDK defaults `https://api-<appId>.sendbird.com` and `wss://ws-<appId>.sendbird.com` (L1018625–1018632).
- **Connect** (`SendbirdManager`, L1689125–1689360): `chatConfig = GET /v1/spaces/{selected-space}/chatConfig` (§2 #5), then `useConnection().connect(chatConfig.userId, {accessToken: chatConfig.sessionToken})` (L1689340–1689355, `useSendbirdConnect` L1011712). Whether `userId` equals the Firebase uid is not stated here. DM channel URLs are built from firebase uids, so it is likely **(inferred)**.
- UIKit container (`SendbirdContainer`, L1689373+): `appId`, `chatOptions: {enableAutoPushTokenRegistration:true, localCacheStorage: MMKV, localCacheConfig: new LocalCacheConfig({maxSize: DynamicConfig.SendbirdMaxCacheSize ?? 256})}`, `uikitOptions.groupChannelList.enableTypingIndicator=true`, Expo platform services. It is gated by the Statsig feature gate `ChatMobile` and is off for free spaces (`useIsFreeSpace`).
- **Unread counts** come first from `chatConfig.channels[]` and then from `useSendbirdOnChannelChanged` (`channel.unreadMessageCount/unreadMentionCount`) (L1689180–1689260).

### Channel URL scheme (`getChatChannelUrl` / `findChatChannelUrl`, L425359–425540)
| channelType (`customType`) | URL |
|---|---|
| `user` (1:1 DM) | `${spaceUid}_${[uidA,uidB].sort().join('_')}` |
| `group_dms` | `${spaceUid}_group_dms_${nanoid12}` (alphabet `0-9a-z`, length 12, L425760–425770) |
| `custom` | `${spaceUid}_custom_${nanoid12}` |
| nearby | prefix `getNearbyChannelPrefix(spaceUid)` = `${spaceUid}_nearby_` (L425767). `isOtherUserNearbyChannel(url, spaceUid, selfUid)` = `url.startsWith(prefix) && url.split(prefix)[1] !== selfUid` (L425614), so the URL is `<spaceUid>_nearby_<ownerUid>` **(inferred)** |

- Custom channel display name: `buildCustomChannelName({name, spaceDisplayName})` = `"${name} | ${spaceDisplayName}"`, parsed back by `parseCustomChannelName` (L425414, 426387).
- Range ↔ channelType: `user→Range.user`, `group_dms→Range.groupDm`, `custom→Range.custom` (L425584). The Range enum values are `user, nearby, room, space, custom, groupDm` (L426300–426312).
- DMs are opened with `sdk.groupChannel.getChannel(url)` under queryKey `['sendbirdSdk','groupChannel',url]` (L1011449). On `ResourceNotFound` the app calls `POST /v1/chat/channel` (§2 #8), then refetches.

### Queries / collections
| Purpose | Call | L |
|---|---|---|
| Custom channels (`useCustomChannels`) | `createMyGroupChannelListQuery({customTypesFilter:['custom'], metadataKey:'spaceUid', metadataValues:[spaceUid], includeEmpty:true, includeMetaData:true, includeFrozen:false, limit:100})`, looped while `hasNext`, sorted by `name` | 1010827 |
| Group DMs (`useGroupDmsChannels`) | same with `customTypesFilter:['group_dms']` | 1490414 |
| Unread list (`useUnreadChannelList`, key `['sendbird-unread-channels']`) | `createMyGroupChannelListQuery({includeEmpty:true, includeFrozen:false, includeMetaData:true, unreadChannelFilter: UNREAD_MESSAGE, limit:100})` | 1012610 |
| Ghost channels (`useMarkGhostChannelsAsRead`) | For each unread channel: `getChannelMetadata` → `spaceUid`. If `customType==='user'` and the other member is not a current space user or the space is not in `useSelfSpaces`, call `channel.markAsRead()` once per URL | 1012701–1012930 |
| Message list | UIKit `createGroupChannelFragment` with custom Header/Input/MessageList (L1493986). The message collection uses UIKit defaults; the app does not override them. UIKit default list query: `{includeEmpty:false, limit:20}` (L1311808) | 1493986 |
| Thread replies (`useFetchThreadReplies`) | `parent.getThreadedMessagesByTimestamp(ts, {prevResultSize: <module const>, nextResultSize:0, includeReactions:true, reverse:true})`, infinite query | 1012022 |
| Send | `channel.sendUserMessage / sendFileMessage` | 1682043, 1682108 |
| Read | `channel.markAsRead()` | 1681343, 1681421 |

Nearby/room "session" chat is **not** Sendbird. It goes through the WS `chat` op and `notification` (§3).

---

## 5. Daily.co (verified live 2026-11-11)

- After `join {roomName: <floorId>, teleportTarget: {type: zone, zoneId}}` the server sends
  `room {roomName: <floorId>, dailyUrl: "https://kumospace.daily.co/<id>", dailyToken: <JWT, ~350 chars>}`.
  The Daily room is **per floor**, not per zone. Then `entities` with the self entity (`zoneId` set) and
  `notification {type: "enter", message: "<name> joined the Floor"}`.
- The official app creates the call object with `startAudioOff: true, startVideoOff: true,
  subscribeToTracksAutomatically: false` (camera constraints 640×640 @24 fps) and subscribes only to the
  participants it should hear.
- **Daily `participant.info.userId` is the census key (the per-session entity id), not the Firebase uid.**
  `userName` is the display name. One user can be present twice (desktop and phone) with the same Firebase uid and
  different entity ids, so "self" must be identified by the entity id from `entities[self:true]`, never by uid.
- Rule used by our client: subscribe (camera, microphone, screen) only to participants whose `userId` is the key of a
  census person in the same `zoneId` as us; everyone else stays unsubscribed. The base subscription profile is set to
  unsubscribed before joining.

### Before this section was verified
- No REST endpoint. Credentials only arrive in the WS `room` frame: `{roomName, dailyToken, dailyUrl}` → `setDailyCredentials({token, url})` (L1725595–1725612). `useDailyCredentials` just reads `state.daily.credentials` (L798113).
- The call is joined with `callObject.join({url, token})` **(inferred; `r8.join(r9)` at L1686560)**. On failure it captures to Sentry, sets credentials to null, waits `min(1000*attempt, 3000)` ms and sends `{op:'refreshDailyToken'}` (L1686660–1686700). The server answers with a `refreshDailyToken` frame `{dailyToken, dailyUrl}` (see the server ops above), not with `room`: no `room` frame came within 8 s of the request (2026-12-11). Tokens live 300 s (`exp - iat`).
- Leaving: `useLeaveDailyCall().mutate()` plus WS `join {}` (L792664).

### Daily's SFU protocol (read 2026-12-01 from daily-js 0.92.2 and its call machine)

Kumospace uses daily-js **0.92.2** in call-object mode, topology **sfu**; one Daily room per Floor (the floor call
had 12–13 participants). The call machine is public:
`https://c.daily.co/call-machine/versioned/0.92.2/static/call-machine-object-bundle.js`. Inside it is
**mediasoup-client 3.21.0** (`t.version="3.21.0"`; remote SDP origin `mediasoup-client-v3.21.0`); Daily wraps
mediasoup's requests in its own signalling. Implemented by `core/libs/daily-sfu` on `core/libs/mediasoup-client-port` (all facts below re-read from the
bundle on 2026-12-01 while writing it; module names are the call machine's).

1. **Room lookup** (`roomsCheck`). `POST https://gs.daily.co/rooms/check/{domain}/{room}` (`domain` = `kumospace`,
   `room` = the path of `dailyUrl`), `Content-type: application/x-www-form-urlencoded`, fields in this order:
   `aboutClient` = `{"library":"daily-js","version":"0.92.2"}`, `sessionId` = our participant id (a UUID v4 the client
   makes), `joinToken` = the `dailyToken`. The answer is kept as `meetingPrivacy`: `roomName`, `roomId`,
   `needToRequest` (its presence marks success; otherwise `error`: `nbf-room`, `exp-room`, …), `accessLevel`,
   `worker {workerId, wssUri, group}`, `sigAuthz`, `geoGroup`, `permissions`, `domainProps`, `roomProps`, optional
   `iceConfig`, and `joinProps` = the token's claims (`u` user name, `ud` user id, `o` owner, `error` such as
   `exp-token` / `nbf-token`). An empty answer means the room does not exist. The meeting string is
   `{domain}/{roomName}`. ICE: `iceConfig {iceServers, iceTransportPolicy, exp (s)}` from the lookup, else
   `GET https://gs.daily.co/rooms/ice/{domain}/{room}` → `{iceConfig}`, else `stun:stun.l.google.com:19302`.
2. **Signalling socket** (`WssSigChannel`) to `worker.wssUri`; on a failed first connect daily-js retries (3 attempts,
   1425 ms apart) and odd attempts use the alternate host (`.wss.` → `-wss.`). Every frame is JSON
   `{"msgStr": "<type>", "msgData": …}`; `join-for-sig` also carries `mtgStr` (the meeting string) and `from` (our
   session id): msgData `sfuRequired: true`, `presence` (below), `sigAuthz`, `mtgSession {id}` (a new UUID; on a
   rejoin the id the server acked, plus `topology: "sfu"`), `aboutClient`. Joined = the first `sig-ack` (`topology`,
   `mtgSession {id}`, `sigAuthz`, `presences` (everyone already there), counts `activeCount`,
   `fullParticipantsCount`, `passiveCount`, `serverTS`, `clientSupportState`). **Keep-alive**: every 2 s, if nothing
   arrived for 1.9 s, the client sends `sig-ack {lTs: <ms>}` (the server echoes `lTs`); after 10 s of silence with an
   ack outstanding it drops the socket and rejoins after 500 ms; after 5 min with no traffic either way it leaves.
   **Presence heartbeat (required; verified live 2026-12-02).** On the first `sig-ack` daily-js sets the local
   `joinedAt` to the ack's `serverTS` (`setJoinedAt(getServerTS)` in `sigChannelConnect`), then
   `sigChannelConnected` runs `_heartbeat` at once and every **5 s** (`mtgsEvtsHeartbeatInterval`): each beat sends
   `sig-presence` with the full minimal presence (`maybeSendPresence({forceSend: true})`, so `joinedAt` included),
   plus telemetry (`sig-logs`, and every ~15 s `sig-ks-row {table: "mtgs_evts", …}`; the telemetry is not needed). The
   server forgets a participant whose last presence is older than ~30 s: about **35 s** after the last `sig-presence`
   it closes the socket (a bare WebSocket Close, no code, no message before it) and from then on closes every rejoin
   with that session id right after acking its `join-for-sig` (the socket lives ~0.2 s). A new session id is accepted
   again (for another 35 s without heartbeats). Observed with a client that sent no presence after `join-for-sig`:
   the close came 35–37 s after the join on every run, with or without `join-as-new-peer` and transports, alone on the
   Floor and not. Remote daily-js also ignores a participant without `joinedAt` (no `participant-joined`). The official
   app (captured 2026-12-02 over CDP, mic and camera off) sends per 2 s `sig-ack {lTs}`, per 5 s `sig-presence`
   (`{id, rtcType, name (encodeURI'd, "Ihor%20Kravtsov"), user_id, joinedAt, browser, networkQualityState,
   networkThreshold}`), per ~15 s `sig-ks-row`.
   **`sigAuthz` renewal.** About every 30 s the server answers a keep-alive with a `sig-ack` that also carries a new
   `sigAuthz` (JWT claims `s` session id, `m` meeting string, `o`, `ud`, `p` permissions, `iat`, `exp` = `iat` + 300 s);
   daily-js stores every `sigAuthz` it gets (`updateSigAuthz`) and uses the latest for rejoins and `join-as-new-peer`.
   **Reconnect** (`retryFailedConnection`): unless a `moveMeeting` named the worker, daily-js looks the room up again
   first (same `sessionId` and token; the answer gives the worker and a fresh `sigAuthz`), then sends `join-for-sig`
   with the last sent presence, the latest `sigAuthz`, the acked `mtgSession.id` and `topology`. After 10 min alone
   in the meeting it sends `sig-reset-session {mtgSession: {id: <new uuid>}}`.
   (The earlier note about `PING{json}` / `PONG{json}` here was Sendbird's socket on the same page: Daily's bundles
   contain no PING/PONG.) Other server frames: `sig-batch {msgs: [...]}`, `sig-presence` (`from` = the peer,
   msgData = their presence, `"sig-disconnect"` or null when they left, `leftReason`), `sig-msg` (app messages),
   `sig-session-data-updated`, `room-deleted`, `{moveMeeting: {wssUri, workerId}}`.
3. **Presence** is the participant's public state minus defaults (`getMinimalNonDefaultPresenceData`), so absent
   fields are defaults: `audioState`/`videoState` default `"U"` (user-muted); `""` is on; other reasons are `B`
   blocked, `D` device in use, `R` remote-muted, `N` not present, `I`/`O` bandwidth. Fields: `id`, `name`, `user_id`,
   `rtcType {impl: "sfu"}`, `joinedAt`, `screenVideo`/`screenAudio` (booleans) or `screenVideoState`, `userData`,
   `participationType` (`full`; `hidden`/`audioconf` are not tiles), `networkQualityState`. Name and user id come from
   the token (`joinProps.u`, `joinProps.ud`). Leaving sends `sig-presence` with msgData `"sig-disconnect"`.
4. **Requests** (`SoupSFU.sendSoupMsg`): `{msgStr, msgData: {..., _sendTs: "<ms>.<seq>"}}`; the answer is a frame
   with `tag: "soup"` whose `msgData._kTs` equals our `_sendTs`; it may hold `error` (`{name, message}`, e.g.
   `LimitsError`, `PermissionsError`) or `canceled`. Unanswered after 15 s → canceled. daily-js matches answers by
   strict equality (`t._kTs === e`, the `_sendTs` string), errors included, so the server must echo the string as
   sent; `{canceled: true, error: "Message await canceled"}` is made by the client itself (on the 15 s timeout and
   `cancelWaitingResponses` when the socket goes), not sent by the server. Flow: `join-as-new-peer`
   `{h264Profile, sigAuthz}` → `routerRtpCapabilities` (+ recording / streaming / transcription state);
   `device.load` (no `preferLocalCodecsOrder`); `create-transport {direction: "send"|"recv"}` →
   `transportOptions {id, iceParameters, iceCandidates, dtlsParameters}` (the client adds its ICE servers);
   `connect-transport {transportId, dtlsParameters}` (our role `client`); `send-track {transportId, kind,
   rtpParameters, paused, appData {mediaTag, is_owner, user_id, user_name, paused, width/height for video}}` →
   `producerInfo {id}`; `recv-track {mediaTag, mediaPeerId, rtpCapabilities (= device.rtpCapabilities),
   spatialLayer}` → `consumerParameters {id, producerId, kind, rtpParameters}`; then `resume-consumer {consumerId}`.
   No-wait messages: `close-consumer`, `close-producer`, `pause-producer`/`resume-producer {producerId}`,
   `close-connection {}` (on leave, before the disconnect presence). Codec options: microphone
   `{opusFec, opusPtime}`, camera `{videoGoogleStartBitrate: 1000}`, screen none; audio has no encodings, the camera
   simulcast encodings come from the room's send settings.
5. **SFU notifications** (`tag: "soup"` without `_kTs`): `tracks` = the full list of `[peerId, mediaTag]` pairs,
   `ptracks {peerId: [mediaTag, …]}` = per-peer replacements (empty list = none). daily-js has no request for the
   list: leaving the SFU (a rejoin too) clears its `tracksMap`, and it waits for the server to push `tracks` (also
   read from a request's answer, which goes through the same handler); `consumerClosed` /
   `consumersClosed`, `producersClosed`, `activeSpeaker` + `volume`, `sendSettings`, `layerRestart`, `action`
   (recording / streaming states). Media tags: `cam-audio`, `cam-video`, `screen-audio`, `screen-video` (custom tracks
   use their own names).
6. **Media**: one send and one receive WebRTC transport (mediasoup, Unified Plan "Chrome111" handler); the client
   consumes only the tracks it subscribes to (Kumospace subscribes by proximity, see above). Stream ids are
   `soup-<mediaTag>`. mediasoup-client adds a `probator` receive m-section after the first video consumer.

## 6. Push notifications
- `usePushTokenRegistration` (L1405266–1405500): token = `platformService.notificationService.getFCMToken()`. With `createExpoNotificationService` (L1689805) that is `expo-notifications.getDevicePushTokenAsync().data`, the native FCM token (L1478026). It is registered with **Sendbird** via `sdk.registerFCMPushTokenForCurrentUser(token)` and re-registered on `onTokenRefresh`. `unregisterFCMPushTokenForCurrentUser` is available too. On iOS the UIKit's `enableAutoPushTokenRegistration` uses `getAPNSToken` **(inferred)**.
- **No Kumospace backend endpoint** for push tokens. Expo push tokens are not used.

## 7. Firebase Auth
- SDK: `@react-native-firebase/auth` (modular API `getAuth()`); config is native (§0).
- Sign-in methods (L1726960–1727260, L1730881):
  - Email/password: `signInWithEmailAndPassword` (`useSignInWithPassword`).
  - Google: `GoogleSignin.configure({webClientId: EXPO_PUBLIC_GOOGLE_WEB_CLIENT_ID})` → `GoogleSignin.signIn()` → `GoogleAuthProvider.credential(idToken)` → `signInWithCredential`.
  - Apple: `appleAuth.performRequest({requestedOperation: LOGIN, requestedScopes:[EMAIL, FULL_NAME]})` → `OAuthProvider('apple.com').credential({idToken: identityToken, rawNonce: nonce})` → `signInWithCredential`.
  - Microsoft: `signInWithRedirect(getAuth(), new OAuthProvider('microsoft.com'))`.
  - No email-link, custom-token or sign-up flow in app code. The Firebase JS-SDK REST paths at L465294–474855 are library code.
- Password reset goes through the Kumospace backend (`POST /v1/account/resetPassword {email}`), not `sendPasswordResetEmail`.
- Sign-out (`useSignOut`, L1683329): clears AsyncStorage keys, `ws.close()`, Sendbird disconnect, `signOut(getAuth())`.
- Backend auth: REST uses the `Authorization: Bearer <Firebase ID token>` header. WS uses the `?idToken=<Firebase ID token>` query parameter. Sendbird uses its own `sessionToken` from chatConfig.

### 7.1 Sign-in options for a third-party client (verified 2026-11-11)

- Both Firebase keys work from any client (no Android/iOS app restriction): the Android key from §0 and the web key
  `AIzaSyBE7rhrGFL4k4cq_c9LN6N-3bjoBkMV7j0` used by www.kumospace.com and the desktop app.
- Native Google Sign-In is not available to us: it needs an OAuth client registered for our package/bundle and
  signing cert in Kumospace's Google Cloud project. Google accepts only these redirect URIs for the web client
  `927524943108-imd1…`: `https://kumospace.firebaseapp.com/__/auth/handler`, `https://www.kumospace.com/__/auth/handler`
  (`localhost` and custom schemes give `redirect_uri_mismatch`).
- **Desktop hand-off (the way to do Google, Microsoft, SSO in our app).** The desktop app opens
  `https://www.kumospace.com/auth/redirect/desktop` in the system browser. The page signs the user in on the web if
  needed (any provider), then calls `POST /v1/account/desktop/token` (Bearer id token, no body) → `{idToken: <Firebase
  custom token>}` and navigates to `kumospace://login?token=<custom token>[&linkedPath=…]`. The desktop app
  (`app.asar` → `src/deepLinks.js`) registers the `kumospace` scheme and signs in with the custom token.
  A client exchanges it with `POST identitytoolkit/v1/accounts:signInWithCustomToken {token, returnSecureToken:true}`
  → `{idToken, refreshToken, expiresIn}`, then `accounts:lookup` for email and name. Custom tokens are short-lived (1 h).
- **Session transfer.** Any signed-in client can mint such a token with `POST /v1/account/desktop/token` and hand it
  to another device (QR code, deep link). The receiver gets its own independent Firebase session; the long-lived
  refresh token never leaves the first device. Verified with `kumo-cli transfer-token | kumo-cli --session … login --token-stdin`.
- The desktop app stores its Firebase user in `localStorage["firebase:authUser:<webKey>:[DEFAULT]"]`
  (`stsTokenManager.refreshToken`); `kumo-cli login --from-desktop` reads it over CDP for development.
- Sendbird `userId` from `chatConfig` equals the Firebase uid.
