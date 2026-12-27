# iMessage relay: plan

Written December 23, 2026, from research, and brought up to date as it's built. The work is in epic #1335, part of the Companion app (#1279).

## Recommendation

An iMessage relay is possible, and it should be an optional part of the Companion app on the Mac. The Mac reads the Messages app’s own history and asks Messages to send replies. Your Apple Account stays in Messages, and nothing pretends to be an Apple device.

A first version would do this:

- Show recent conversations on Ideal OS, both one-to-one and group
- Show new messages, including SMS and RCS if your iPhone forwards them to the Mac
- Send text to a conversation that already exists

It would leave out sending reactions, edits, typing indicators and read receipts. Those need either Accessibility control of the Messages window or macOS security turned off.

The app on Ideal OS is partly built already. [PR 697](https://github.com/moxonhq/moxon-os/pull/697), open since December 11, has a Chat app and a chat service that runs on made-up data. The relay could become its first real source.

The main costs are that the Mac must be on and awake, and that the app needs access to your message history. Start with a small test on one Mac, then a version that only reads.

## How it would work

Messages would travel over the direct, encrypted home connection that mouse sharing already uses, extended to carry messages.

```text
Apple and your iPhone
  <-> Messages app, on your Mac
  <-> Companion app, on your Mac: reads the Messages database, and later asks Messages to send
  <-> relay service, on Ideal OS: over the home network, encrypted
  <-> Chat app, on Ideal OS: through documents in the database
```

Syncing through the vault would also work away from home. It’s a worse fit at first, because the device syncs only once a minute, and your messages would be stored in the vault for good.

## The first version: reading only

These choices were made when building started:

- The Companion app reads the conversations the user picks, at most 100, and leaves out one-time login codes. `chat.db` is only ever read, and System Integrity Protection stays on.
- Messages have a connection of their own, so they can't hold up the mouse. The wire format is in `crates/computer-link/src/messages.rs`.
- Showing messages is off at first on the device, and the Mac must be allowed there. Being allowed to share the mouse doesn't count.
- The device keeps the last 30 days of a conversation, up to 500 messages. That answers whether it keeps a history: a short one, so messages can be read while the Mac is away.
- The Mac looks for changes twice a second, and compares the recent messages of each chosen conversation with fingerprints of what it passed on. That way it finds edits, unsent messages and deletions too.
- What's no longer shared is erased from the device, and so is everything when the Mac is removed or the setting is turned off. If the device is away when sharing is turned off on the Mac, that's done when it's back.
- Messages are in no backup or restore point, and never sync through the vault.
- Nothing can be sent from the device at first. See [Sending](#sending) for what came next.

Both ends have been tested together with made-up messages. A real device and a real Messages database come next.

## Sending

Text can be sent to a conversation that's shared, once the user turns on "Allow replies" in the Companion app. It's off at first. These choices were made:

- The Companion asks Messages to send, by its scripting `send` command, and then looks for the message in `chat.db`. Only that counts as sent.
- **Nobody gets a message twice.** The Mac notes a message's id on disk before it sends it, and never sends that id again. After a lost connection the device hands over what it has no answer to, with the same id, and the Mac says what came of it.
- When the Mac can't tell, Chat says so, and only the user decides whether to try again. Nothing is tried again by itself.
- A message that the Mac doesn't answer for in 90 seconds is shown as not confirmed. It doesn't go out by surprise when the Mac is back hours later.
- Files, answers to one message, reactions and edits can't be sent.
- On the device, any app with permission to write messages could send as the user. Only Chat has it.

## What a Mac app can do with Messages

Apple has no API for reading messages, so every relay that uses your own Mac reads the Messages database, `~/Library/Messages/chat.db`.

| Task | How | What it needs |
| --- | --- | --- |
| Read conversations and history | Open `chat.db` read-only | Full Disk Access |
| Notice new messages | Watch the database files, and also check at intervals | Full Disk Access |
| Send text or a file | Messages’ scripting `send` command | Automation permission for Messages |
| Send standard reactions | Scripting the Messages window ([imsg](https://raw.githubusercontent.com/openclaw/imsg/main/README.md)) | Automation, and probably Accessibility |
| Edit, unsend, reply in a thread, show typing, mark as read | Control the Messages window ([Beeper’s library](https://github.com/beeper/platform-imessage)) | Accessibility |
| The same without touching the window | Load code into Messages ([BlueBubbles](https://docs.bluebubbles.app/private-api/installation)) | System Integrity Protection turned off |

- **A send can fail while Messages reports success.** This [happens on macOS 26](https://github.com/openclaw/imsg/blob/main/docs/send.md). After each send, the relay must look for the message in the database. If it isn’t there, it should say so and never resend by itself, or people could get it twice.
- **Sending files may need write access.** Sending straight from Desktop or Downloads can fail, so imsg first copies the file into the Messages folder.
- **SMS and RCS come through the iPhone.** They reach the Mac when [Text Message Forwarding](https://support.apple.com/en-us/102545) or Messages in iCloud is on.
- **Reading on Ideal OS won’t mark a message as read** on your iPhone in the first version.
- **An iPhone app can’t do this job.** iOS gives apps no access to message history, so the relay has to be a Mac.

### macOS 27.3 makes the permission harder to give

macOS 27.3 [came out on December 14, 2026](https://www.huntress.com/blog/macos-tcc-privacy-controls). [Apple’s release notes](https://developer.apple.com/documentation/macos-release-notes/macos-27_3-release-notes) describe the change:

- Full Disk Access can be limited to chosen folders, and Apple steers people to that.
- Giving an app everything now takes several warnings.
- Permissions given before the update stay in effect.

Limiting the app to the Messages folder is what we’d want. Apple’s [support page](https://support.apple.com/en-us/149699) explains how to choose folders, but doesn’t name that one. One person [reported](https://talk.tidbits.com/t/macos-27-3-makes-app-permissions-scarier-and-more-confusing/34940) that an app could then read `chat.db` but not the attachments. This has to be tested, and so does whether sending by script now shows new warnings.

## Existing relays

Beeper’s current approach is the closest to what we’d build: it works on your own Mac, with no server and with macOS security left on.

| Relay | How it works | What we can take from it |
| --- | --- | --- |
| [BlueBubbles](https://docs.bluebubbles.app/private-api) | A Mac server with apps for other devices. Its extra features load code into Messages. | Proof that a Mac relay is useful. The extra features need security turned off, so we shouldn’t copy them. |
| [Beeper Desktop](https://help.beeper.com/en_US/chat-networks/new-imessage-on-macos-getting-started-guide) | Reads the database and controls Messages in the background. Chats stay on that Mac. | Its [library](https://github.com/beeper/platform-imessage) is MIT licensed and written in Swift. It covers reactions, edits and typing. |
| [imsg](https://github.com/openclaw/imsg) | A command-line tool that reads the database and sends by script. Needs macOS 14 or later. | The same basic design as our first version. |
| Beeper Mini (2023) | Connected to Apple’s servers without a Mac. | It was [shut down](https://www.tomsguide.com/phones/rip-beeper-mini-imessage-on-android-is-now-truly-done) in January 2024 after Apple’s blocks. Don’t build this kind. |

Two Rust libraries read the database. [imessage-database](https://docs.rs/crate/imessage-database/4.1.0/source/Cargo.toml) is GPL, which doesn’t fit Ideal OS’s MIT and Apache licence. [imessage-db](https://docs.rs/crate/imessage-db/0.1.0/source/Cargo.toml) is MIT but only at version 0.1.0. The app already uses SQLite, so reading the few tables we need ourselves is also reasonable.

## Risks

- **Privacy.** Your messages, other people’s words and one-time login codes would reach a second computer. The relay should be off at first, send only recent conversations, and stay out of the vault and backups.
- **Access on the Mac.** Full Disk Access given to the whole Companion app would cover far more than Messages. Ask for the Messages folder only where macOS allows it.
- **Who can send.** Anything on Ideal OS that can use the relay could text people as you. Only the messages app should have that right, and it should need your permission.
- **Apple’s changes.** The database has no documented format, and Apple tightened access this month. An update could break the relay without warning.
- **Reliability.** On some macOS 26 Macs, messages [stopped reaching the database](https://github.com/BlueBubblesApp/bluebubbles-server/issues/890) until a system service was restarted. The relay should show when it last heard from Messages.
- **Account bans are unlikely here, but not ruled out.** Apple [blocked iMessage on some Macs](https://androidcentral.com/apps-software/beeper-drops-imessage-integration-after-apple-bans-linked-macs) linked to Beeper’s cloud service in January 2024. Beeper had verified 30 cases among about 3,500 users. Our relay would send through Messages itself, at the speed a person types.
- **Apple’s terms are unclear.** The [iCloud terms](https://www.apple.com/legal/internet-services/icloud/) forbid interfering with the service, and name access by scripts as an example. They don’t say whether scripting your own Messages app counts.

## First test, December 24

Reading and sending both work on macOS 27.2.1, using a small signed test tool on one Mac.

- **Reading:** the tool could open the database once it had Full Disk Access, and was refused without it.
- **New messages:** five texts from a phone reached the database 2.3 seconds after they were sent. That includes the network and any difference between the two clocks.
- **Sending:** one message went out by script and was in the database 2.4 seconds later, marked as delivered.
- **Texts to yourself** appear twice, as sent and as received, so the relay has to show them once.

Still to test, on macOS 27.3 or later: whether access can be limited to the Messages folder, and whether sending brings up new warnings. Group chats, SMS and attachments haven’t been tried.

## Steps

1. **Bring the Chat app up to date** (#1336). It allows one chat service at a time, which is enough for this.
2. **Reading only:** read the chosen conversations on the Mac (#1337), choose them in the Companion app (#1338), carry them to the device (#1339) and show them in the Chat app (#1340).
3. **Names from Contacts,** in place of phone numbers.
4. **Sending text,** with the check after each send.
5. **Pictures and other attachments.**
6. **Reactions and replies in a thread,** only if they're missed, by the way Beeper does it.

On macOS 27.3 or later, also find out whether access to the Messages folder alone is enough.

## Open questions

- Is it fine that new messages come only while the Mac is awake and on the same network?
- Are text replies enough at first, without reactions?

## Sources

Apart from the first test above, this is from reading documentation and code.

- Apple: [macOS 27.3 release notes](https://developer.apple.com/documentation/macos-release-notes/macos-27_3-release-notes), [announcement for developers](https://developer.apple.com/news/?id=oqng0zjk), [limiting an app to folders](https://support.apple.com/en-us/149699), [Text Message Forwarding](https://support.apple.com/en-us/102545), [iCloud terms](https://www.apple.com/legal/internet-services/icloud/)
- Relays: [imsg](https://github.com/openclaw/imsg) and its [notes on sending](https://github.com/openclaw/imsg/blob/main/docs/send.md), [Beeper’s guide](https://help.beeper.com/en_US/chat-networks/new-imessage-on-macos-getting-started-guide) and [library](https://github.com/beeper/platform-imessage), [BlueBubbles](https://docs.bluebubbles.app/private-api)
- Background: [how the Messages database works](https://fatbobman.com/en/posts/deep-dive-into-imessage/), [Huntress on macOS 27.3](https://www.huntress.com/blog/macos-tcc-privacy-controls), [Android Central on the Beeper bans](https://androidcentral.com/apps-software/beeper-drops-imessage-integration-after-apple-bans-linked-macs)
