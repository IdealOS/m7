//! The network, through matrix-rust-sdk: rooms and messages as [`crate::net`] says them.
//!
//! What's said of a room comes from the SDK's `Timeline`, built when it's asked for and
//! dropped again: it folds edits, reactions and deletions into the messages they're of,
//! and decrypts them. It reads what the SDK's own store has, and asks the server only
//! for older messages than that.

use std::time::Duration;

use futures_util::StreamExt;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::notification_settings::RoomNotificationMode;
use matrix_sdk::room::edit::EditedContent;
use matrix_sdk::room::reply::{EnforceThread, Reply};
use matrix_sdk::room::{ParentSpace, Receipts};
use matrix_sdk::ruma::events::reaction::ReactionEventContent;
use matrix_sdk::ruma::events::relation::{Annotation, RelationType};
use matrix_sdk::ruma::events::room::message::{
    AddMentions, MessageFormat, MessageType, RoomMessageEventContentWithoutRelation,
};
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent, MessageLikeEventType};
use matrix_sdk::ruma::{EventId, OwnedEventId, RoomId, UInt, UserId};
use matrix_sdk::{Client, HttpError, RoomDisplayName, RoomMemberships, RoomState};
use matrix_sdk_ui::timeline::{
    EventTimelineItem, MembershipChange, MsgLikeKind, RoomExt, Timeline, TimelineDetails,
    TimelineItemContent, TimelineReadReceiptTracking,
};
use serde_json::Value;

use crate::engine::KEEP;
use crate::net::{Attachment, Done, Fail, Known, Msg, Net, Page, Person, Reaction, Room};

/// How many messages are asked for at once, going back.
const STEP: u16 = 50;
/// What a message says that this device has no key for.
pub const LOCKED: &str = "This message is encrypted, and this device doesn't have its key.";

/// The network, as `client`'s account.
pub struct MatrixNet {
    pub client: Client,
}

impl MatrixNet {
    fn room(&self, id: &str) -> Done<matrix_sdk::Room> {
        RoomId::parse(id)
            .ok()
            .and_then(|id| self.client.get_room(&id))
            .ok_or_else(|| Fail::Refused("You aren't in this room any more.".into()))
    }

    fn me(&self) -> Done<&UserId> {
        self.client.user_id().ok_or_else(|| Fail::Later("signed out".into()))
    }
}

fn event_id(id: &str) -> Done<OwnedEventId> {
    EventId::parse(id).map_err(|_| Fail::Refused("The message has no proper id.".into()))
}

/// What an HTTP failure means for what was asked.
pub fn http_fail(e: &HttpError) -> Fail {
    let Some(api) = e.as_client_api_error() else {
        return match e {
            HttpError::Reqwest(_) | HttpError::RefreshToken(_) => Fail::Later(e.to_string()),
            _ => Fail::Refused(e.to_string()),
        };
    };
    let status = api.status_code.as_u16();
    if status == 429 || status == 401 || status >= 500 {
        return Fail::Later(e.to_string());
    }
    Fail::Refused(format!("The server refused it: {e}"))
}

fn fail(e: matrix_sdk::Error) -> Fail {
    match &e {
        matrix_sdk::Error::Http(e) => http_fail(e),
        _ => Fail::Refused(e.to_string()),
    }
}

/// A quick answer or none: what fails is tried again later anyway.
fn soon() -> RequestConfig {
    RequestConfig::new().timeout(Duration::from_secs(20)).retry_limit(1)
}

impl Net for MatrixNet {
    async fn room(&self, id: &str) -> Done<Known> {
        let Ok(room) = self.room(id) else { return Ok(Known::Nothing) };
        match room.state() {
            RoomState::Joined => {}
            RoomState::Left | RoomState::Banned => return Ok(Known::Left),
            _ => return Ok(Known::Nothing),
        }
        if room.is_space() {
            return Ok(Known::Nothing);
        }
        let me = self.me()?;
        let name = match room.display_name().await {
            Ok(
                RoomDisplayName::Named(n)
                | RoomDisplayName::Aliased(n)
                | RoomDisplayName::Calculated(n)
                | RoomDisplayName::EmptyWas(n),
            ) => n,
            _ => "Empty room".into(),
        };
        let known = room.members_no_sync(RoomMemberships::JOIN).await.unwrap_or_default();
        let read_only = known
            .iter()
            .find(|m| m.user_id() == me)
            .is_some_and(|m| !m.can_send_message(MessageLikeEventType::RoomMessage));
        let mut members: Vec<Person> = known
            .iter()
            .filter(|m| m.user_id() != me)
            .map(|m| Person { id: m.user_id().to_string(), name: m.name().to_owned() })
            .collect();
        if members.is_empty() {
            // The whole list isn't fetched until it's needed; the server names a few.
            members = room
                .heroes()
                .await
                .iter()
                .map(|h| Person {
                    id: h.user_id.to_string(),
                    name: h.display_name.clone().unwrap_or_else(|| h.user_id.localpart().to_owned()),
                })
                .collect();
        }
        members.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Known::In(Box::new(Room {
            name,
            kind: if room.is_dm() { "direct" } else { "group" },
            space: space_of(&room).await,
            members,
            member_count: room.joined_members_count(),
            encrypted: room.encryption_state().is_encrypted(),
            muted: room.user_defined_notification_mode().await == Some(RoomNotificationMode::Mute),
            read_only,
        })))
    }

    async fn page(&self, id: &str, at_least: usize, back_to: Option<&str>) -> Done<Page> {
        let room = self.room(id)?;
        let me = self.me()?;
        let timeline = room
            .timeline_builder()
            .track_read_marker_and_receipts(TimelineReadReceiptTracking::AllEvents)
            .build()
            .await
            .map_err(|e| Fail::Later(format!("its messages can't be read: {e}")))?;
        loop {
            let (count, reached) = {
                let items = timeline.items().await;
                let events = items.iter().filter_map(|i| i.as_event());
                let reached =
                    back_to.is_none_or(|to| events.clone().any(|e| e.event_id().is_some_and(|id| id == to)));
                (events.filter(|e| shown(e)).count(), reached)
            };
            if (count >= at_least && reached) || count >= KEEP {
                break;
            }
            match timeline.paginate_backwards(STEP).await {
                Ok(false) => {}
                Ok(true) => break,
                // What there is does for now: the rest comes another time.
                Err(e) => {
                    log::info!("chatd-matrix: older messages wait: {e}");
                    break;
                }
            }
        }
        let read = timeline.latest_user_read_receipt(me).await.map(|(id, receipt)| {
            let at = receipt.ts.map_or(0, |t| i64::from(t.0));
            (id.to_string(), at)
        });
        let messages = messages_of(&timeline, &room, me).await;
        Ok(Page { messages, read })
    }

    async fn send(&self, room: &str, text: &str, reply_to: Option<&str>, txn: &str) -> Done<String> {
        let room = self.room(room)?;
        let content = RoomMessageEventContentWithoutRelation::text_plain(text);
        let content = match reply_to {
            Some(to) => {
                let reply = Reply {
                    event_id: event_id(to)?,
                    enforce_thread: EnforceThread::MaybeThreaded,
                    add_mentions: AddMentions::Yes,
                };
                room.make_reply_event(content, reply)
                    .await
                    .map_err(|e| Fail::Refused(format!("What it answers can't be found: {e}")))?
            }
            None => content.into(),
        };
        let sent = room.send(content).with_transaction_id(txn.into()).with_request_config(soon()).await;
        sent.map(|r| r.response.event_id.to_string()).map_err(fail)
    }

    async fn edit(&self, room: &str, id: &str, text: &str) -> Done<()> {
        let room = self.room(room)?;
        let content = EditedContent::RoomMessage(RoomMessageEventContentWithoutRelation::text_plain(text));
        let edit = room
            .make_edit_event(&event_id(id)?, content)
            .await
            .map_err(|e| Fail::Refused(format!("It can't be edited: {e}")))?;
        room.send(edit).with_request_config(soon()).await.map(|_| ()).map_err(fail)
    }

    async fn redact(&self, room: &str, id: &str) -> Done<()> {
        self.room(room)?.redact(&event_id(id)?, None, None).await.map(|_| ()).map_err(|e| http_fail(&e))
    }

    async fn react(&self, room: &str, id: &str, emoji: &str, on: bool) -> Done<()> {
        let room = self.room(room)?;
        let id = event_id(id)?;
        if on {
            let content = ReactionEventContent::new(Annotation::new(id, emoji.into()));
            return room.send(content).with_request_config(soon()).await.map(|_| ()).map_err(fail);
        }
        let me = self.me()?;
        let (_, related) = room
            .load_or_fetch_event_with_relations(&id, Some(vec![RelationType::Annotation]), Some(soon()))
            .await
            .map_err(fail)?;
        for event in related {
            if let Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Reaction(r))) =
                event.raw().deserialize()
                && let Some(r) = r.as_original()
                && r.sender == me
                && r.content.relates_to.key == emoji
            {
                room.redact(&r.event_id, None, None).await.map_err(|e| http_fail(&e))?;
            }
        }
        Ok(())
    }

    async fn read(&self, room: &str, id: &str) -> Done<()> {
        let id = event_id(id)?;
        let receipts = Receipts::new().fully_read_marker(id.clone()).public_read_receipt(id);
        self.room(room)?.send_multiple_receipts(receipts).await.map_err(fail)
    }

    async fn mute(&self, room: &str, on: bool) -> Done<()> {
        let room = self.room(room)?;
        let settings = self.client.notification_settings().await;
        let done = if on {
            settings.set_room_notification_mode(room.room_id(), RoomNotificationMode::Mute).await
        } else {
            settings.delete_user_defined_room_rules(room.room_id()).await
        };
        done.map_err(|e| Fail::Refused(format!("The server refused it: {e}")))
    }
}

/// The space `room` is in, if both say so.
async fn space_of(room: &matrix_sdk::Room) -> Option<(String, String)> {
    let mut parents = std::pin::pin!(room.parent_spaces().await.ok()?);
    while let Some(parent) = parents.next().await {
        if let Ok(ParentSpace::Reciprocal(space) | ParentSpace::WithPowerlevel(space)) = parent {
            let name = space.display_name().await.ok()?.to_string();
            return Some((space.room_id().to_string(), name));
        }
    }
    None
}

/// Whether `e` is one of the messages, rather than something else that happened.
fn shown(e: &EventTimelineItem) -> bool {
    match e.content() {
        TimelineItemContent::MsgLike(m) => {
            matches!(
                m.kind,
                MsgLikeKind::Message(_)
                    | MsgLikeKind::Sticker(_)
                    | MsgLikeKind::Poll(_)
                    | MsgLikeKind::Redacted
                    | MsgLikeKind::UnableToDecrypt(_)
            )
        }
        TimelineItemContent::MembershipChange(c) => membership(c.change(), "").is_some(),
        _ => false,
    }
}

/// "Ada joined", or nothing for a change nobody needs told of.
fn membership(change: Option<MembershipChange>, who: &str) -> Option<String> {
    let did = match change? {
        MembershipChange::Joined | MembershipChange::InvitationAccepted | MembershipChange::KnockAccepted => {
            "joined"
        }
        MembershipChange::Left => "left",
        MembershipChange::Invited => "was invited",
        MembershipChange::Kicked => "was removed",
        MembershipChange::Banned | MembershipChange::KickedAndBanned => "was banned",
        _ => return None,
    };
    Some(format!("{who} {did}"))
}

async fn messages_of(timeline: &Timeline, room: &matrix_sdk::Room, me: &UserId) -> Vec<Msg> {
    let items = timeline.items().await;
    let mut messages = Vec::new();
    for e in items.iter().filter_map(|i| i.as_event()).filter(|e| shown(e)) {
        // What this device is still sending has no id yet.
        let Some(id) = e.event_id() else { continue };
        let name = match e.sender_profile() {
            TimelineDetails::Ready(p) => p.display_name.clone(),
            _ => match room.get_member_no_sync(e.sender()).await {
                Ok(Some(m)) => Some(m.name().to_owned()),
                _ => None,
            },
        };
        let mut m = Msg {
            id: id.to_string(),
            kind: "text",
            sender: Person {
                id: e.sender().to_string(),
                name: name.unwrap_or_else(|| e.sender().localpart().to_owned()),
            },
            mine: e.sender() == me,
            text: String::new(),
            html: None,
            sent: i64::from(e.timestamp().0),
            reply_to: None,
            thread: None,
            reactions: Vec::new(),
            attachments: Vec::new(),
            mentions_me: false,
            edited: None,
            redacted: false,
            txn: sent_with(e),
        };
        match e.content() {
            TimelineItemContent::MembershipChange(c) => {
                let who = c.display_name().unwrap_or_else(|| c.user_id().localpart().to_owned());
                m.kind = "system";
                m.text = membership(c.change(), &who).unwrap_or_default();
            }
            TimelineItemContent::MsgLike(like) => {
                m.reply_to = like.in_reply_to.as_ref().map(|r| r.event_id.to_string());
                m.thread = like.thread_root.as_ref().map(|r| r.to_string());
                m.reactions = e
                    .reactions()
                    .iter()
                    .map(|(emoji, by)| Reaction {
                        emoji: emoji.clone(),
                        count: by.len() as u64,
                        mine: by.contains_key(me),
                    })
                    .collect();
                match &like.kind {
                    MsgLikeKind::Message(message) => {
                        say(&mut m, message.msgtype());
                        m.mentions_me = !m.mine
                            && (e.is_highlighted()
                                || message.mentions().is_some_and(|x| x.room || x.user_ids.contains(me)));
                        if message.is_edited() {
                            m.edited = Some(
                                e.latest_edit_json()
                                    .and_then(|j| j.get_field::<i64>("origin_server_ts").ok().flatten())
                                    .unwrap_or(m.sent),
                            );
                        }
                    }
                    MsgLikeKind::Sticker(s) => {
                        m.text = s.content().body.clone();
                    }
                    MsgLikeKind::Poll(_) => {
                        m.kind = "notice";
                        m.text = "A poll, which can't be shown here.".into();
                    }
                    MsgLikeKind::Redacted => m.redacted = true,
                    MsgLikeKind::UnableToDecrypt(_) => {
                        m.kind = "notice";
                        m.text = LOCKED.into();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        messages.push(m);
    }
    messages
}

/// The id this device sent `e` with, which the server tells only the one that did.
fn sent_with(e: &EventTimelineItem) -> Option<String> {
    let unsigned: Value = e.original_json()?.get_field("unsigned").ok()??;
    Some(unsigned.get("transaction_id")?.as_str()?.to_owned())
}

/// Fill `m` with what `message` says.
fn say(m: &mut Msg, message: &MessageType) {
    let html = |f: &Option<matrix_sdk::ruma::events::room::message::FormattedBody>| {
        f.as_ref().filter(|f| f.format == MessageFormat::Html).map(|f| f.body.clone())
    };
    let number = |n: Option<UInt>| n.map(u64::from);
    match message {
        MessageType::Text(t) => {
            m.text = t.body.clone();
            m.html = html(&t.formatted);
        }
        MessageType::Emote(t) => {
            m.kind = "emote";
            m.text = t.body.clone();
            m.html = html(&t.formatted);
        }
        MessageType::Notice(t) => {
            m.kind = "notice";
            m.text = t.body.clone();
            m.html = html(&t.formatted);
        }
        // A file's name, and what was written with it if anything was.
        MessageType::Image(f) => {
            let i = f.info.as_deref();
            m.attachments.push(Attachment {
                name: f.filename().to_owned(),
                mime: i.and_then(|i| i.mimetype.clone()),
                size: number(i.and_then(|i| i.size)),
                width: number(i.and_then(|i| i.width)),
                height: number(i.and_then(|i| i.height)),
            });
            m.text = f.caption().unwrap_or_default().to_owned();
            m.html = html(&f.formatted_caption().cloned());
        }
        MessageType::Video(f) => {
            let i = f.info.as_deref();
            m.attachments.push(Attachment {
                name: f.filename().to_owned(),
                mime: i.and_then(|i| i.mimetype.clone()),
                size: number(i.and_then(|i| i.size)),
                width: number(i.and_then(|i| i.width)),
                height: number(i.and_then(|i| i.height)),
            });
            m.text = f.caption().unwrap_or_default().to_owned();
            m.html = html(&f.formatted_caption().cloned());
        }
        MessageType::Audio(f) => {
            let i = f.info.as_deref();
            m.attachments.push(Attachment {
                name: f.filename().to_owned(),
                mime: i.and_then(|i| i.mimetype.clone()),
                size: number(i.and_then(|i| i.size)),
                width: None,
                height: None,
            });
            m.text = f.caption().unwrap_or_default().to_owned();
            m.html = html(&f.formatted_caption().cloned());
        }
        MessageType::File(f) => {
            let i = f.info.as_deref();
            m.attachments.push(Attachment {
                name: f.filename().to_owned(),
                mime: i.and_then(|i| i.mimetype.clone()),
                size: number(i.and_then(|i| i.size)),
                width: None,
                height: None,
            });
            m.text = f.caption().unwrap_or_default().to_owned();
            m.html = html(&f.formatted_caption().cloned());
        }
        other => m.text = other.body().to_owned(),
    }
}
