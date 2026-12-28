# The chat service interface

Every chat service implements this interface, and the Chat app (`apps/chat`) is built against it rather than against any one service. `chatd-imessage` (a Mac's messages, and text sent through the Mac) implements it on the device, and `chatd-dummy` (made-up friends, M12) under `make mac`; `chatd-matrix` (a Matrix account, through matrix-rust-sdk) implements it under `make mac`, and is to follow on the device (#1396). Zulip or others could follow the same way. The plan is `docs/chat-app-plan.md`; the Rust types are in `crates/protocol/src/chat.rs`, and the TypeScript ones are generated into the SDK.

It follows Mail's pattern. A service keeps documents in the database in sync with its network, whether any app is open or not. An app reads those documents with live queries and acts by changing them, and the service tells the network. Apps never talk to the network, and nothing secret goes into documents: a service keeps its sign-in in `secretsd`.

## Documents

The schemas are `schemas/ChatAccount.json`, `schemas/Conversation.json` and `schemas/Message.json`. Every field is bounded there, and writes are checked.

### ChatAccount

One per signed-in account.

| field | what it is |
|---|---|
| `service` | Which kind of service keeps it: `dummy`, `matrix`, ... |
| `user` | The account's own id on its network, such as `@josh:matrix.org`. |
| `name`, `server` | Its display name, and the server it signs in to. |
| `syncing`, `error`, `signedOut`, `lastSync` | What the service is doing, written only when it changes. |
| `stored` | `{messages, bytes}`: how much is kept on this device. |
| `bridges` | For each network bridged into the account: `{network, status, error?}`, `status` being `connected`, `disconnected` or `needsLogin`. |

### Conversation

One per room or chat, summed up for lists, so a list of conversations is one live query.

| field | what it is |
|---|---|
| `account` | Link to its `ChatAccount`. `service` is copied here too. |
| `remoteId` | The room's id on its network. |
| `name`, `kind` | Its name, and `direct`, `group` or `channel`. |
| `network` | `matrix` for a native room, or the network it's bridged from: `whatsapp`, `signal`, `telegram`, `imessage`, `instagram`, `sms`, `discord`, ... |
| `space` | `{id, name}` of the space it's in (a Matrix space, a Discord-style server), if any. There's no Space document: the app lists the spaces its conversations name. |
| `members`, `memberCount` | Up to 50 members (`{id, name, contact?, photo?}`, `contact` linking to a `Contact` where a match is clear, and `photo` a small picture), and how many there are in all. |
| `lastMessage` | `{text, sender, sent}`: the newest message's first 200 characters on one line, who sent it, and when. |
| `unread`, `mentions` | How many messages after `readUpTo` are from others, and how many of those mention the user. |
| `muted`, `encrypted` | Muted by the user; end-to-end encrypted. |
| `readUpTo` | Messages sent up to this time (ms since the epoch) are read. |
| `readOnly` | Nothing can be sent or changed in it from here, only read and muted. The app offers no more. |
| `textOnly` | New messages of plain text can be sent in it, but no answers to one, reactions, edits or deletions. The app offers no more. |
| `pending`, `syncError` | See [Acting](#acting). |

### Message

One per message, linking to its conversation. A service may keep only a window of recent messages per conversation as documents and page older ones in on demand.

| field | what it is |
|---|---|
| `conversation` | Link to its `Conversation`. |
| `remoteId` | Its id on the network; none until an outbox message is sent. |
| `kind` | `text` (or none), `emote`, `notice`, or `system` (a line such as "Ada joined"). |
| `sender` | `{id, name, contact?, me?}`; `me` is true for the account's own messages. |
| `text`, `truncated` | Plain text, cut at 64 KB (then `truncated`). |
| `formatted` | The formatted body as a `simplehtml` tree, made from the network's HTML and sanitized; at most 64 KB, else left out. Apps show it through the compositor's `html` node and never render HTML themselves. |
| `sent` | When, in ms since the epoch. |
| `replyTo`, `thread` | Links to the message it answers, and to the root of the thread it's in. |
| `reactions` | Up to 20 of `{emoji, count, mine}`, summed by emoji. |
| `attachments` | Up to 32 of `{blob?, name, type, size, width?, height?}`. |
| `mentionsMe`, `edited`, `redacted` | It mentions the user; when it was last edited; it was deleted (its text is gone). |
| `outbox`, `txnId`, `sendError` | See [Acting](#acting). |
| `pending`, `syncError` | See [Acting](#acting). |
| `read` | Kept for older data. Services track reading per conversation (`readUpTo`) instead, so reading a busy room is one write, not one per message. |

Indexes: `Message` on `sent`, `remoteId`, `outbox` and `pending`, with `conversation` found through db's links; `Conversation` on `remoteId`, `lastMessage.sent`, `space.id`, `unread` and `pending`.

## Acting

The app changes documents, and the service tells the network. These are the same shapes as Mail's outbox and pending labels.

- **Send:** create a `Message` with `outbox: true`, `conversation`, `text`, `sent` (now), a fresh `txnId`, and `replyTo` for a reply. The service sends it, then fills `remoteId`, `sent` and `sender`, and clears `outbox`. A send the network refuses gets `sendError` and stays in the outbox: clear `sendError` to try again, or delete the document to discard it. The `txnId` goes with the send, so a send cut short (the service stopped after the network took it) is recognized rather than sent twice. Sending also reads the conversation.
- **React, edit, delete:** change a message's `reactions` (turn the user's `mine` on or off, and its `count`), `text`, or set `redacted: true`, and set `pending: true`. Only the user's own messages can be edited or deleted. The service applies the change upstream, clears `pending`, and records `edited` for an edit. A change the network refuses is put back, with `syncError` saying why. Reactions are summed again (each emoji once, none at 0).
- **Read and mute:** set a conversation's `readUpTo` (the newest message's `sent`) or `muted`, and `pending: true`. The service sends the read receipt or the mute, works out `unread` and `mentions` again, and clears `pending`.

The service watches for these with live queries on `outbox` and `pending`, so changes made with no network go out when it's back. It writes nothing that wouldn't change, so a quiet account adds no history.

## Bus methods

Several chat services run at once, one for each network. Each claims a name of its own: `chat-` and its kind, which is its accounts' `service` (`chat-imessage`, `chat-matrix`, `chat-dummy`). One that fails or signs out leaves the others running. A grant covers one service, so the app holds one for each it knows (`service:chat-imessage`). It opens a `presence` stream on each service that has an account, and sends `typing` to the one that keeps the conversation. These methods are for tools and Settings, and for what isn't kept:

| method | params | result |
|---|---|---|
| `status` | none | `ChatStatus`: the service kind, how its accounts are signed in to (`sign_in`: `companion`, `user` or `server`), and each account's id, user, state (`signed_out`, `syncing`, `idle`, `error`), message, last sync, and whether the device is `verified` (none where that means nothing) |
| `watch` | none, streamed | `ChatStatus` now, then each change |
| `sign_in` | `{server?, user?, password?}` | `ChatStatus` (`refused`, `unavailable`, `needs_password`). What each service needs differs, as its status says; the dummy takes anyone. Streamed, it can say `{"approve": {url, code}}` on the way: the user opens the page in a browser, on any computer, and approves this device there. Dropping the stream gives up. |
| `sign_out` | `{account}` | null; the sign-in is forgotten, the documents stay (`not_found`) |
| `sync` | none | null: a sync has started (`not_signed_in`) |
| `presence` | none, streamed | `{"presence": {user, state, last_active?}}` for each person now, then `presence` and `{"typing": {conversation, users}}` parts as they happen |
| `typing` | `{conversation, typing}` | null: tells the network the user is typing, or stopped. Say it again every few seconds while typing goes on (`not_found`, `not_signed_in`) |
| `verify` | `{account}`, streamed | `{"compare": {emoji: [{symbol, name}]}}` once another of the user's devices has accepted, then the end when both sides agree (`refused` when they don't, or the other device says no; `not_found`). Giving up the request cancels it |
| `verify_answer` | `{account, same}` | null: whether the emoji `verify` showed are the ones on the other device (`not_found` when none are being compared) |
| `recover` | `{account, key}` | null: the device is verified with the account's recovery key, which isn't kept (`refused` for a wrong one, `not_found`) |

Error codes beside the bus's own: `not_signed_in`, `not_found`, `refused`, `unavailable`, `needs_password` (the server takes only a user name and a password: ask for them, and sign in again).

Presence and typing are short-lived, so they go on a stream rather than into documents. Apps may only publish and subscribe to topics under their own id, which is why this is a streamed method rather than a topic.

## Rules for every service

- Leave other services' documents alone. The live queries on `outbox` and `pending` find every service's messages: act only on those in your own conversations, and say nothing of the rest.
- Chat content is untrusted input. Bound every field to the schema's limits, cut long bodies, and turn HTML into a `simplehtml` tree in a sandboxed worker (as maild's `html-worker` does) before it goes into `formatted`.
- Write nothing that wouldn't change.
- Bulk queries ask db for only the fields they need, since a bus message is at most 4 MiB. The Chat app reads a timeline's `formatted` trees in a query of their own, at most 40 of them.
- Link senders and members to `Contact` documents where a match is clear.
- Keep protocol details inside the service: nothing outside `chatd-*` knows a network's own types.

## chatd-imessage

`crates/chatd-imessage` keeps the conversations a Mac shares (#1335). The Companion app on the Mac reads them from Messages, and passes them over the home network to `computersd`, which hands them on once the user has turned that on and allowed the Mac, in Settings under Chat. It never connects to anything itself, and takes them from `computersd` alone (the `relay_` methods in `crates/computer-link/src/relay.rs`).

- There's a `ChatAccount` for each Mac, whose `user` is the Mac's key. Reading and muting stay on the device. Its conversations are `readOnly`, and a message put in the outbox gets `sendError`, until the user turns on "Allow replies" in the Companion. Then they're `textOnly`.
- A message in the outbox is handed to the Mac, which sends it through Messages and says what came of it once it has looked for it there. Nobody may get one twice, so the Mac never sends the same id again, and the device hands it over again after a lost connection. One the Mac says nothing of for 90 seconds gets `sendError`. Trying that again is still the same message. Only when the Mac has said that it failed, or that it can't tell, is trying again a new one.
- At most 30 days of a conversation are kept, and 500 messages. A sign-in code is left out by the Mac, and so are the contents of attachments: only their names come.
- The photo of a member, from the Mac's contacts, comes on its own, and is a small JPEG in `members[].photo`. For someone without one there, Chat shows the photo of the `Contact` with their address or number, which maild fetches from Google.
- What the Mac no longer shares is erased, with its history. So is everything of a Mac that's removed, or when it's turned off in Settings.
- It takes nothing from the Mac for granted: it bounds every field, as the rules above say.

## chatd-matrix

`crates/chatd-matrix` keeps Matrix accounts, through [matrix-rust-sdk](https://github.com/matrix-org/matrix-rust-sdk). Several can be signed in at once.

- **Signing in.** Settings asks for a server (`matrix.org` if none is given). If the server has its users approve devices in a browser, as matrix.org does, `sign_in` says `approve` with the page and its code, and waits. That works for an account made with GitHub or Google, and no password comes near the device. A server that only has passwords gets `needs_password`. The password is used once and never kept.
- **What's kept where.** The sign-in and the key of the SDK's stores are a secret in `secretsd`. The SDK's own stores (rooms, messages, encryption keys) are encrypted SQLite files in a folder for each account, under `/data/chat-matrix` or `--state`. Signing out tells the server, and removes the secret and the folder. The documents stay.
- **Rooms.** Each room the user has joined is a conversation: `direct` for a chat with one person, else `group`. Spaces only give their name to the rooms in them. Invitations aren't shown. A room the user leaves is erased.
- **Messages.** A new conversation starts with its newest 50 messages, and at most about 500 are kept. After time away, the service goes back to the newest message it has, so nothing in between is missing (up to those 500). People joining and leaving are `system` messages, and don't count as unread. Attachments come as names and sizes only.
- **How it follows the network.** News of a room only marks it. `Engine::refresh` then reads how the whole room stands, with edits, reactions and deletions folded in, and writes what differs. Lost or repeated news does no harm.
- **Encryption.** Messages in encrypted rooms are read and sent. One this device has no key for says so, and changes when the key comes. Until the device is verified it can't read what was written before it signed in, and other people's apps may warn about it. **Verify…** beside the account in Settings asks the user's other devices: one accepts, both show seven emoji, and the user says whether they're the same. Or the user types the account's recovery key, which is used once and not kept. Either way the service then gets the key backup's key, and older messages become readable.
- **Typing** goes both ways. Who is around isn't known: the sync it uses doesn't say.

### On the Pi 4

Measured on 2026-12-28 on a Pi 4 with 2 GB, with a real matrix.org account in three rooms. The agreed limit is 100 MB of memory at rest and 200 MB while syncing.

| | |
| --- | --- |
| Program | 90 MB, 59 MB without its symbols |
| Memory with no account | 11 MB |
| Most memory during the first sync | 63 MB |
| Memory at rest | 59 to 61 MB: 19 MB of its own, the rest its program, which the system can drop and read again |
| First sync | The first room after 3 seconds, all 102 messages after 17 |
| Its stores on the card | 1 to 7 MB |
| Processor at rest | 0.1% of one core |
| Written to the card at rest | 1.6 MB in 10 minutes, or 230 MB a day |

The SDK must be told that only one program uses its stores (`CrossProcessLockConfig::SingleProcess`). Its default is a lock renewed on disk 20 times a second, which wrote 150 KB/s, or 13 GB a day, with nothing going on.

`crates/chatd-matrix/tests` runs it against a pretend homeserver, over HTTP on this machine.

## In no backup

`ChatAccount`, `Conversation` and `Message` documents (`protocol::chat::TYPES`) are in no backup and no restore point, and db refuses to sync them to other devices. A chat service gets them from its network again.

## chatd-dummy

`crates/chatd-dummy` keeps one made-up account, "You" (`@you:dummy.example`), with seven conversations. There are direct chats on Matrix, WhatsApp and Telegram, groups on Signal and iMessage (the iMessage one muted), and two Discord-style channels in a "Makers Guild" space. Their history includes formatted messages, replies, reactions, a mention and an attachment. Its iMessage bridge needs a new sign-in, so the app's banner shows.

- A friend answers each message the user sends after a moment (typing on the `presence` stream first): an answer to a question, else a reply, now and then quoting it in a group or reacting to it too.
- Every 90 seconds someone says something unprompted, sometimes mentioning the user, and every 20 seconds someone's presence changes.
- Sends that say `/fail` are refused, as is every tenth send, so Try again and Discard can be tried. Editing or deleting someone else's message is refused and put back.
- `--still` turns off the unprompted messages, presence changes and the tenth-send refusals. app-shot runs it that way, on its fixed clock (`"chat": true` in a screenshot setup).

`make mac` runs it, so the Chat app has someone to talk to.
