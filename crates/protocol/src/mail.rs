//! Mail: `maild` keeps a Gmail account (and its contacts) in sync as documents.
//!
//! maild runs whether any app is open or not, and apps need only the database.
//! Mail lives there: an `Email` per message, a `Thread` per conversation (what a
//! list of mail shows, which maild keeps up), a `Label` per Gmail label, and one
//! `MailAccount` with where sync has got to and what maild is doing (`syncing`
//! and `progress` during a full sync, the last `error`, `signedOut`).
//!
//! An email with an HTML body keeps its text in `text` and, when it fits, the
//! HTML as a simple HTML tree in `htmlTree`, for the compositor's `html` node:
//! made by `html-worker`, a sandboxed program maild starts for each one, so
//! maild never parses a stranger's HTML itself.
//!
//! Apps change mail by changing documents, and maild tells Gmail:
//!
//! - **Labels** (read, archive, star, trash, a label): set an email's `labels`
//!   and `read`, and `pending: true`. maild sends Gmail the difference from the
//!   email's `gmailLabels` (what Gmail last said), then sets `gmailLabels` and
//!   clears `pending`. Gmail's own changes meanwhile are merged, the app's made
//!   again on top; a change Gmail refuses is put back, and
//!   `MailAccount.refused` says why (`at`, `subject`, `why`). A thread's change is a
//!   change to each of its emails; maild sums up the `Thread` again at once.
//! - **How much is stored**: `MailAccount.stored` (`emails`, `bytes`), and how
//!   far back the backfill has reached, `MailAccount.backfill` (`before`,
//!   `done`, and what `backfill` set: `off`, `since`, `keepDays`, `all`; with
//!   none of `since`, `keepDays` and `all`, the last [`DEFAULT_KEEP_DAYS`]).
//! - **Sending**: create an `Email` with `outbox: true`, `from` (the account),
//!   `to`, `cc`, `bcc`, `subject`, `text`, a `date`, and for a reply `replyTo`
//!   (a link to the email answered) and its `threadId`, and any files to send
//!   as `attachments`: `{name, type, blob: {"$blob": hash}}` each (at most 20,
//!   25 MB in all, read from db as it's sent). maild sends it and the
//!   document becomes Gmail's copy of what was sent. One Gmail refuses gets
//!   `sendError` (clear it to try again); with no network it waits.
//!
//! **Contacts**: maild keeps the Google account's contacts (the People API) as
//! `Contact` documents (schema `schemas/Contact.json`): `name`, `given`,
//! `family`, `emails`, `phones`, `addresses` and `urls` (each
//! `[{value, label?}]`; an address also has its parts where known: `street`,
//! `extended`, `poBox`, `city`, `region`, `postalCode`, `country`,
//! `countryCode`, with `value` its text), `organization`, `title`, `birthday` (`1990-04-12`
//! or `--04-12`), `notes`, `photo` (a small picture, fetched from `photoUrl`
//! soon after a sync; not written back), and Google's `resourceName` and `etag`. The first
//! sync reads them all; after that only what changed (People's sync token, kept
//! in `MailAccount.contacts` with `count`, `synced` and the last `error`).
//! To change one, an app edits it and sets `pending: true`; to make one, it
//! creates a Contact (with a `name`) and `pending: true` and no
//! `resourceName`; to delete one, it sets `deleted` and `pending`. maild writes
//! it to Google and the document becomes Google's copy. If the contact changed
//! at Google meanwhile, the app's version is written over it. A change Google
//! refuses gets `syncError`. Reading contacts needs the contacts scope:
//! signing in with `osctl mail login` asks for it.
//!
//! **Calendars**: maild keeps each calendar the user shows
//! in Google Calendar (and the primary one) as a `Calendar` document (schema
//! `schemas/Calendar.json`: `calendarId`, `name`, `color`, `primary`...) and
//! its events from 30 days back to 90 days ahead as `Event`s
//! (`schemas/Event.json`), a repeating event as one `Event` for each time.
//! An Event's `start` and `end` are a date for an all-day event and otherwise
//! an RFC 3339 time with its offset; `startMs` and `endMs` are the same in ms
//! since the Unix epoch, for ordering and ranges. The first sync of a calendar
//! reads the window, then Google's sync token gives what changed; each new day
//! it reads the window again. How it went is in `MailAccount.calendar`
//! (`count`, `synced`, `error`); an app may set `hidden` on a Calendar to stop
//! showing it. As with contacts, an app changes an event (`title`, `start`,
//! `end`, `allDay`, `timeZone`, `location`, `notes`, kept consistent with
//! `startMs` and `endMs`) or makes one (without `eventId`) and sets `pending:
//! true`, or sets `deleted` and `pending` to delete it; maild writes it to
//! Google and the Event becomes Google's copy. A change to a time of a
//! repeating event changes that time alone. A change Google refuses (a
//! calendar the account may only read, `access` reader) gets `syncError`.
//! Calendars need the calendar scope (sign in again).
//!
//! Meeting invites: an `Email` with a `text/calendar` part has it read into
//! `invite` (`method`, `uid`, `title`, `start`, `end`, `timeZone`,
//! `organizer`...; see `schemas/Email.json`). Its `uid` is the synced Event's
//! `uid` (Google's `iCalUID`). To answer it, an app sets `reply` (`accepted`,
//! `tentative` or `declined`) and `pending` on that Event, and `replySeries`
//! to answer for every time of a repeating one; maild sends Google only that
//! answer, Google emails the organizer, and the account's attendee in
//! `attendees` shows it.
//!
//! maild claims `mail` for what tools and Settings need: signing in and out, a
//! sync now, and its status. Its tokens are kept in `secretsd`. `login` gets
//! them on the device: it opens Google's sign-in in the Web app and takes the
//! answer on a loopback port. `connect` takes them from elsewhere (`osctl mail
//! login --client FILE` runs Google's sign-in on a computer with a browser and
//! sends them).
//!
//!
//! Sync: [`FULL_SYNC_MESSAGES`] messages first (the inbox, then the newest of
//! the rest, each shown as it comes), then Gmail's history
//! from where that left off, looked at every [`POLL_SECS`] seconds (and on
//! `sync`). When Gmail no longer has the history that far back, maild syncs in
//! full again.

use serde::{Deserialize, Serialize};

/// The name maild claims.
pub const SERVICE: &str = "mail";

/// The document types that are mail, all of which Gmail holds too: offsite backups
/// leave them out unless asked, and dbd erases deleted ones for good after a week.
pub const TYPES: [&str; 4] = ["Email", "Thread", "Label", "MailAccount"];

/// Whether a document is an email still to be sent: the one kind of mail Gmail doesn't
/// hold, so backups and restore points have it whatever mail they leave out.
pub fn is_unsent(doc_type: &str, data: &serde_json::Map<String, serde_json::Value>) -> bool {
    doc_type == "Email" && data.get("outbox") == Some(&serde_json::Value::Bool(true))
}

/// What `sendError` says of an unsent email brought back from a backup. It may have
/// gone since the backup, so it waits to be asked for; `sendStarted` is set too, so
/// that maild then looks for it in Gmail before sending.
pub const RESTORED: &str =
    "it came back from a backup. If you try again, Gmail is checked first, so it won't go twice.";

/// How many messages a full sync fetches: the inbox's first, then the newest
/// of the rest.
pub const FULL_SYNC_MESSAGES: u32 = 2000;

/// How many older messages the backfill fetches at each look: after the first
/// sync, maild works back through older mail this many at a time, every
/// [`POLL_SECS`], until it has it all (or reaches the date set with `backfill`).
pub const BACKFILL_BATCH: usize = 100;

/// How many emails older than what `backfill` keeps maild removes from
/// this device at each look (Gmail keeps them), so a big cut doesn't hold the
/// database for long.
pub const PRUNE_BATCH: usize = 500;

/// How often maild asks Gmail what changed, in seconds.
pub const POLL_SECS: u64 = 60;

/// Largest body kept in an `Email`'s `text`, in bytes; longer ones are
/// cut and the email marked `truncated` (a document's data is at most 1 MiB).
pub const MAX_BODY_BYTES: usize = 256 * 1024;

/// maild's methods.
///
/// | method       | params              | result |
/// |--------------|---------------------|--------|
/// | `status`     | none                | [`MailStatus`] |
/// | `watch`      | none                | streamed [`MailStatus`]es: now, then each change |
/// | `connect`    | [`ConnectParams`]   | [`MailStatus`]: signed in, and a sync started |
/// | `login`      | [`LoginParams`]     | [`MailStatus`], once the user has signed in to Google in the Web app (up to [`LOGIN_TIMEOUT_SECS`]): send it with a longer timeout |
/// | `disconnect` | none                | null: the tokens are forgotten (the mail stays) |
/// | `sync`       | none                | null: a sync has started (or one is running) |
/// | `backfill`   | [`BackfillParams`]  | null: older mail is fetched (back to `since`), or not; mail before `since` is removed here (not from Gmail) |
/// | `open_attachment` | [`OpenAttachmentParams`] | [`crate::import::OpenResult`]: the attachment is a document and open in the app for its type |
pub mod method {
    pub const STATUS: &str = "status";
    pub const WATCH: &str = "watch";
    pub const CONNECT: &str = "connect";
    /// Sign in on this device: maild opens Google's sign-in in the Web app,
    /// takes Google's answer on a loopback port, and keeps the tokens as
    /// `connect` does. A second `login` ends one still waiting.
    pub const LOGIN: &str = "login";
    pub const DISCONNECT: &str = "disconnect";
    pub const SYNC: &str = "sync";
    pub const BACKFILL: &str = "backfill";
    /// [`super::PicturesParams`], streamed: how an email's pictures from the
    /// web are coming, once the app has set its `showWebImages`. Parts are
    /// [`crate::progress::Part`]s, in pictures, each with how much of the one
    /// under way has come, in bytes; it ends when they're written to the
    /// email's `webImages`, or at once if it isn't waiting for them.
    pub const PICTURES: &str = "pictures";
    /// Open an email's attachment in the app for its type: the first time,
    /// fetched from Gmail and imported by importd's `open_file` (as a
    /// `Document`, for a PDF), which opens it; after that, the same document
    /// again, which the email's `attachmentDocs` names.
    pub const OPEN_ATTACHMENT: &str = "open_attachment";
}

/// Params of `open_attachment`: attachment `index` (from 0, in the Email's
/// `attachments`) of Email `email`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenAttachmentParams {
    pub email: String,
    pub index: usize,
}

/// Params of `pictures`: the Email's id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PicturesParams {
    pub email: String,
}

/// Error codes maild sends, besides the broker's.
pub mod code {
    /// No account is connected (see `connect`).
    pub const NOT_CONNECTED: &str = "not_connected";
    /// Gmail couldn't be reached: no network, or Google is down.
    pub const UNREACHABLE: &str = "unreachable";
    /// Gmail refused: the sign-in expired or was revoked. From `login`: Google
    /// said no (the user cancelled, or Google wouldn't give a token).
    pub const REJECTED: &str = "rejected";
    /// `login` has no OAuth client to sign in with: none given, none set with
    /// `maild --client FILE`, and none kept from an earlier sign-in.
    pub const NO_CLIENT: &str = "no_client";
    /// `login` ended without an answer: it waited [`super::LOGIN_TIMEOUT_SECS`],
    /// or another `login` started.
    pub const ABANDONED: &str = "abandoned";
    /// `open_attachment`: there's no such email, or attachment of it.
    pub const NOT_FOUND: &str = "not_found";
}

/// What maild is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MailState {
    /// No account connected.
    SignedOut,
    Syncing,
    /// Up to date, waiting for the next look.
    Idle,
    /// The last sync failed; `message` says why. It tries again later.
    Error,
}

/// How far a full sync has got, in messages.
pub use crate::progress::Progress;

/// Result of `status`, and each part of `watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MailStatus {
    pub state: MailState,
    /// The account's address, once connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// What went wrong, in the `error` state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// When the last sync finished, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync: Option<i64>,
    /// A full sync's progress, while one runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
}

/// Params of `backfill`: whether to fetch older mail, and how far back: since a
/// day (`since`, milliseconds since the Unix epoch), the last `days` days (a
/// window that moves with the clock), or, with neither, all of it. Mail older
/// than that is removed from this device (not from Gmail).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackfillParams {
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
}

/// How many days of mail an account keeps until `backfill` says otherwise: the
/// last year, so a big mailbox doesn't outgrow a small device.
pub const DEFAULT_KEEP_DAYS: u32 = 365;

/// How long `login` waits for the user to sign in, in seconds.
pub const LOGIN_TIMEOUT_SECS: u64 = 600;

/// Params of `login`: the OAuth client to sign in with (a Google Cloud
/// "Desktop app" client), for tools. Apps leave them out: maild then uses the
/// one it was started with (`--client FILE`), or the one kept from the last
/// sign-in.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "MailLoginParams"))]
pub struct LoginParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
}

impl std::fmt::Debug for LoginParams {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("LoginParams").field("client_id", &self.client_id).finish_non_exhaustive()
    }
}

/// Params of `connect`: an OAuth client (a Google Cloud "Desktop app" client)
/// and a refresh token it was given for the Gmail scopes.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConnectParams {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

impl std::fmt::Debug for ConnectParams {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("ConnectParams").field("client_id", &self.client_id).finish_non_exhaustive()
    }
}

/// Properties that change nothing in a mail reader's static picture of an
/// email, by their standard names: text sizing on phones, font smoothing,
/// focus outlines, the pointer, selection, transitions, printing. `osctl
/// mail css` lists the CSS tally's rows for these (and Outlook's own
/// `mso-…` and premailer's `-premailer-…`) apart from the rest, so the
/// ranked list starts with what changes how mail looks.
const CSS_NO_EFFECT: &[&str] = &[
    "text-size-adjust",
    "interpolation-mode",
    "font-smoothing",
    "osx-font-smoothing",
    "text-rendering",
    "tap-highlight-color",
    "cursor",
    "outline",
    "outline-offset",
    "outline-style",
    "outline-width",
    "outline-color",
    "user-select",
    "pointer-events",
    "caret-color",
    "resize",
    "touch-action",
    "scroll-behavior",
    "will-change",
    "transition",
    "transition-property",
    "transition-duration",
    "transition-timing-function",
    "transition-delay",
    "appearance",
    "speak",
    "page-break-before",
    "page-break-after",
    "page-break-inside",
    "break-before",
    "break-after",
    "break-inside",
    "orphans",
    "widows",
];

/// Whether a CSS tally row (a feature name as maild counts it, such as
/// "property `-webkit-text-size-adjust`") is a property that changes
/// nothing in a mail reader (see [`CSS_NO_EFFECT`]).
pub fn css_no_effect(feature: &str) -> bool {
    let Some(name) = feature.strip_prefix("property `").and_then(|f| f.strip_suffix('`')) else {
        return false;
    };
    if name.starts_with("mso-") || name.starts_with("-premailer-") {
        return true;
    }
    let bare = ["-webkit-", "-moz-", "-ms-", "-o-"].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name);
    CSS_NO_EFFECT.contains(&bare)
}

#[cfg(test)]
mod css_tests {
    use super::css_no_effect;

    #[test]
    fn no_effect_rows_are_properties_a_reader_never_draws() {
        for f in [
            "property `-webkit-text-size-adjust`",
            "property `-ms-text-size-adjust`",
            "property `mso-hide`",
            "property `mso-table-lspace`",
            "property `-premailer-width`",
            "property `-ms-interpolation-mode`",
            "property `cursor`",
            "property `outline`",
            "property `-webkit-font-smoothing`",
            "property `-moz-osx-font-smoothing`",
            "property `transition`",
        ] {
            assert!(css_no_effect(f), "{f}");
        }
        for f in [
            "property `position`",
            "property `box-shadow`",
            "property `-webkit-border-radius`",
            "property (other)",
            "value `outline: none`",
            "value `display: flex`, approximated",
            "element `svg`",
            "property `animation`",
        ] {
            assert!(!css_no_effect(f), "{f}");
        }
    }
}
