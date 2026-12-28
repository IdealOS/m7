# Chat: plan for M12 and real chat services

This plan covers milestone M12 (Chat) in `docs/implementation-plan.md` and the work that follows it: real chat services, starting with Matrix. It follows the same pattern as Mail (`maild` plus `apps/mail`): a service keeps documents in the database in sync with the outside world, and the app is a set of live queries plus a composer.

Read `AGENTS.md` first. Every phase below is its own branch and worktree, lands through a PR, and asks before committing, pushing or opening the PR. Use the Pi only under a lease.

## 1. Goal

One chat app that lets the user talk to friends on any network (WhatsApp, Signal, Telegram, Instagram, iMessage, SMS/RCS, Discord-style group chat) from a single inbox.

## 2. Key decisions

- **Matrix is the first real protocol.** It is an open, versioned standard (spec.matrix.org). Other networks reach the user through Matrix bridges running next to a homeserver, so the device speaks one protocol.
- **Use matrix-rust-sdk** inside the service, including `matrix-sdk-ui` (RoomListService, Timeline) and Simplified Sliding Sync (MSC4186, in the spec and built into Synapse, no proxy needed). Do not hand-write sync or end-to-end encryption.
- **Follow the maild pattern, not a private IPC protocol.** Apps never talk to chat services directly. Services write documents through `dbd`; the app reads them with live queries and changes them to act. Every message crosses `busd`, which checks grants.
- **One chat service interface, several services.** `chatd-dummy` (M12) and `chatd-matrix` both implement it, and the app is built against the interface, not either service. Zulip or Stoat could be added later the same way.
- **Credentials live in `secretsd`.** Nothing secret goes into documents.

## 3. Components

| Piece | Where | What it does |
|---|---|---|
| Schemas | `schemas/` | `ChatAccount`, `Conversation`, `Message` (extend the existing one) |
| Protocol types | `crates/protocol/src/chat.rs` | The service name, its bus methods and params, shared constants and limits |
| Dummy service | `crates/chatd-dummy` | Simulated contacts who reply after a delay, with presence changes (M12) |
| Matrix service | `crates/chatd-matrix` | A Matrix account kept in sync as documents, using matrix-rust-sdk |
| App | `apps/chat` | TypeScript app: accounts, conversation list, timeline, composer |
| Tooling | `osctl chat ...` | Sign in and out, status, sync now, like `osctl mail` |
| Homeserver and bridges | off-device at first | A homeserver on a VPS with the mautrix bridges (see section 7) |

## 4. Documents (the chat service interface, part 1)

Draft these as JSON Schemas in `schemas/`, then let `crates/protocol` generate the Rust and TypeScript types as it does for the others.

- **ChatAccount**: one per signed-in account. `service` (`dummy`, `matrix`, ...), `name`, `user` (the account's own id), status fields written only when they change (`syncing`, `error`, `signedOut`), storage use (`stored`, as `MailAccount.stored` does), and `bridges`: for each bridged network, `network` and `status` (`connected`, `disconnected`, `needsLogin`).
- **Conversation**: one per room or chat. `account` (link), `service`, `remoteId` (the room id), `name`, `kind` (`direct`, `group`, `channel`), `network` (for bridged rooms: `whatsapp`, `signal`, `instagram`, `imessage`, ...), `space` (optional, for Matrix spaces or Discord-style servers), `members` (bounded list, each with name and optional `contact` link), `lastMessage` summary for lists (text snippet, sender, time), `unread`, `mentions`, `muted`, `encrypted`.
- **Message**: extend the existing schema rather than replacing it. Keep `conversation`, `sender`, `text`, `sent`, `read` and `attachments`. Add `remoteId`, `formatted` (sanitized, bounded), `replyTo`, `thread` (optional), `reactions` (summed: emoji, count, whether the user reacted), `edited`, `redacted`, and the write-back fields below. Index `conversation` and `sent` (already there).

Rules carried over from Mail:

- Chat content is untrusted input. Bound every field, cut long bodies, never render HTML except through `simplehtml`.
- Write nothing that wouldn't change, so a quiet account adds no history.
- Bulk queries ask db for only the fields they need, since a bus message is at most 4 MiB.
- Link senders and members to `Contact` documents where a match is clear (see how `maild` does it in `contacts.rs` and `people.rs`).

## 5. Acting on chat (the chat service interface, part 2)

The app changes documents; the service tells the network. The same shape as Mail's outbox and pending labels:

- **Send:** the app creates a `Message` with `outbox: true` (plus `text`, `replyTo`, attachments as blobs). The service sends it, fills `remoteId` and `sent`, and clears `outbox`; a refused send gets `sendError`, and the app offers Try again and Discard. Each send carries its own transaction id so one cut short is not sent twice.
- **Read, react, edit, delete:** the app changes the document and marks it `pending`; the service watches pending documents with a live query, applies the change upstream and clears the mark. A change the network refuses is put back.
- **Bus methods** on the service are only for tools and Settings, as with maild: `sign_in`, `sign_out`, `status`, `sync`. Document them in `crates/protocol/src/chat.rs` with the same table style `secrets.rs` uses.
- **Presence and typing** are short-lived. Publish them over bus pub/sub rather than writing documents.

Write the whole interface up in `docs/chat-service.md`; the M12 "done when" requires it.

## 6. Phases

### Phase 1: M12 as written (interface, dummy service, app)

1. Add the `ChatAccount` and `Conversation` schemas and extend `Message`; add `crates/protocol/src/chat.rs`.
2. Build `crates/chatd-dummy`: a fake account with a few conversations (direct, group, one in a space), contacts who reply after a delay, presence changes, and an occasional refused send to exercise `sendError`.
3. Build `apps/chat`: an account and space rail, the conversation list from one live query (unread and mention counts, network badges), the timeline, the composer, reactions and replies, and a banner when an account or bridge is disconnected. Grants in `package.json` as Mail declares them: read on `ChatAccount` and `Conversation`, read, write and create on `Message`, and `service:chat`.
4. Add the app to the screenshot setup and app-shots, with the dummy service as the data, as Mail uses `maild --fake`.
5. Write `docs/chat-service.md`.

Done when: the M12 criteria in the implementation plan are met. The chat app works against the dummy service, the interface is documented, and `make lint`, `make test`, `make apps-check` and the screenshots pass.

### Phase 2: chatd-matrix against a test account

1. Create `crates/chatd-matrix` with matrix-rust-sdk. Keep its access token, device id and the passphrase for its stores in `secretsd`. Keep the SDK's own SQLite state and crypto stores in a state directory: `/data/chat-matrix` on the device, otherwise under the user's state directory, with a `--state` flag (as `feedd` does).
2. Sign in with `osctl chat sign-in` against a test account on matrix.org (password first; next-gen auth later).
3. Map RoomListService into `Conversation` documents and Timeline into `Message` documents. Only keep a bounded window of recent messages per conversation as documents; page older history in on demand.
4. Implement the outbox and pending write-back from section 5.
5. Handle end-to-end encryption: verify the device from another session, and back up keys with the SDK's key backup.
6. Add a fake transport for tests, as maild has a `Gmail` trait with a pretend account.

Done when: the chat app, unchanged, shows live conversations from the test account, including an encrypted room, sends and reacts, and all of it survives restarting the service and rebooting without signing in again.

### Phase 3: on the Pi

1. Cross-build `chatd-matrix` for aarch64 and add it to the session config and the image.
2. Measure binary size, memory at rest and during sync, and first-sync time on the Pi 4, under an exclusive lease. Record the numbers in `docs/` with the other Pi measurements.

Done when: it runs on the Pi within a memory budget you agree on first.

Done on 2026-12-28, within 100 MB at rest and 200 MB while syncing: the numbers are in [chat-service.md](chat-service.md#on-the-pi-4).

### Phase 4: own homeserver and bridges

1. Deploy a homeserver on a small VPS: Synapse (the most compatible with bridges) or Conduit/Tuwunel (lighter). Domain, TLS and backups.
2. Add bridges one at a time, testing each before the next: Telegram (mautrix-telegram), WhatsApp (mautrix-whatsapp), Signal (mautrix-signal), Google Messages for SMS and RCS (mautrix-gmessages), Instagram (mautrix-instagram), Messenger (mautrix-meta), then Discord, Slack, LinkedIn and X as wanted.
3. iMessage: try the RustPush-based bridge with a hardware key from an old Intel Mac; fall back to mautrix-imessage on a Mac.
4. Detect bridged rooms and set `Conversation.network`; track each bridge's health from its bot's messages and fill `ChatAccount.bridges`.

Done when: messages from each connected network arrive in the chat app and replies go back out as the user.

### Phase 5 (optional): homeserver on the device

Run a lightweight Rust homeserver (a Conduit fork such as Tuwunel) and the bridges on the device, started by `session`. The service and app do not change; only the homeserver URL does.

### Phase 6 (optional): more services

- **Zulip:** a `chatd-zulip` service using Zulip's REST API and its register and long-poll event queue. Organizations map to spaces, channels to conversations, and topics to `Message.thread`. Read the server's feature level and adapt. There is no official Rust library, so write a thin client.
- **Stoat (formerly Revolt):** possible later through its REST and WebSocket API.

## 7. Network notes and risks

- **Most bridges are unofficial.** They act as each network's own web or linked-device client through reverse-engineered protocols. Networks can break them, and account restrictions are possible, especially on Meta's apps.
- **Instagram changes often.** In 2026 the bridge broke once and was rewritten (mautrix-instagram replaced the Instagram mode of mautrix-meta). Plan for monthly bridge updates.
- **Instagram and Meta logins** are sensitive to datacenter IP addresses. If checkpoints appear on the VPS, run that bridge closer to home.
- **iMessage** always needs an Apple hardware identity (a Mac, or a key from one), and Apple has blocked direct approaches before. Test with a secondary Apple ID.
- **Google Messages** needs the user's Android phone online, since the bridge pairs as Messages for Web does.
- **Encryption:** bridged messages are decrypted wherever the bridge runs, so self-host the bridges.
- **Pi resources:** matrix-rust-sdk and its SQLite stores add memory and SD-card writes. Measure in phase 3 before turning it on by default.

## 8. Working instructions for Claude Code

- Read `AGENTS.md`, `docs/feature-list.md`, the M10 and M12 sections of `docs/implementation-plan.md`, `crates/maild` and `apps/mail` before starting. Match their structure and style.
- One phase per branch and worktree. At the end of each phase, run its done-when check and the repo's checks, and report what passed and what is missing before going on.
- Check the current matrix-rust-sdk docs and examples before writing code, since its APIs change between releases. Pin versions in the workspace `Cargo.toml`.
- Keep protocol details inside the service crates. Nothing outside `chatd-*` imports matrix-rust-sdk types.
- Never commit credentials. Test accounts go in `secretsd` or a local, ignored config.
- Update `docs/implementation-plan.md` (the M12 checkboxes and the planned crates in the layout) as work lands.
- Ask before choosing anything this plan leaves open: the exact schema fields, the Pi memory budget, and which homeserver to deploy.

## 9. References

- Matrix specification: https://spec.matrix.org
- matrix-rust-sdk: https://github.com/matrix-org/matrix-rust-sdk
- mautrix bridge docs: https://docs.mau.fi/bridges/
- Zulip API: https://zulip.com/api/
