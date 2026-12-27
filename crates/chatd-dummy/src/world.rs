//! The made-up world the dummy service chats in: the people, their
//! conversations, and what was said before it started. Nobody here is real.

use protocol::chat::Presence;

/// The account's own user.
pub const ME: &str = "@you:dummy.example";
/// What the account's own messages say they're from.
pub const ME_NAME: &str = "You";
/// The pretend server.
pub const SERVER: &str = "dummy.example";

/// Someone to chat with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Person {
    pub id: &'static str,
    pub name: &'static str,
    /// Whether they're around when the service starts.
    pub presence: Presence,
}

pub const PEOPLE: &[Person] = &[
    Person { id: "@ada:dummy.example", name: "Ada Okafor", presence: Presence::Online },
    Person { id: "@ben:dummy.example", name: "Ben Hartley", presence: Presence::Unavailable },
    Person { id: "@chloe:dummy.example", name: "Chloe Ramirez", presence: Presence::Online },
    Person { id: "@dev:dummy.example", name: "Dev Sharma", presence: Presence::Offline },
    Person { id: "@emma:dummy.example", name: "Emma Lindqvist", presence: Presence::Online },
    Person { id: "@felix:dummy.example", name: "Felix Moreau", presence: Presence::Offline },
];

/// The person with this id.
pub fn person(id: &str) -> Option<&'static Person> {
    PEOPLE.iter().find(|p| p.id == id)
}

/// The bridges the account says it has, and how each is: one needs signing in
/// again, so the app's banner has something to show.
pub const BRIDGES: &[(&str, &str, Option<&str>)] = &[
    ("whatsapp", "connected", None),
    ("signal", "connected", None),
    ("telegram", "connected", None),
    ("imessage", "needsLogin", Some("Sign in to iMessage again on the bridge.")),
];

/// A conversation as the world starts it.
pub struct Room {
    pub remote_id: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    pub network: &'static str,
    /// The space it's in: (id, name).
    pub space: Option<(&'static str, &'static str)>,
    /// Who's in it besides the user, by id.
    pub members: &'static [&'static str],
    pub encrypted: bool,
    pub muted: bool,
    /// Messages up to this many minutes ago are read.
    pub read_minutes_ago: i64,
    pub history: &'static [Said],
}

/// Something said before the service started.
pub struct Said {
    /// Who said it (an id in [`PEOPLE`]), or [`ME`].
    pub from: &'static str,
    pub minutes_ago: i64,
    pub text: &'static str,
    /// The same with formatting, as HTML (the service's own, so trusted).
    pub html: Option<&'static str>,
    pub mentions_me: bool,
    /// Answers the message this many places before it in the history.
    pub reply_to: Option<usize>,
    /// (emoji, count, mine)
    pub reactions: &'static [(&'static str, i64, bool)],
    /// (name, MIME type, bytes): a file whose bytes aren't kept.
    pub attachment: Option<(&'static str, &'static str, i64)>,
}

const fn said(from: &'static str, minutes_ago: i64, text: &'static str) -> Said {
    Said {
        from,
        minutes_ago,
        text,
        html: None,
        mentions_me: false,
        reply_to: None,
        reactions: &[],
        attachment: None,
    }
}

const ADA: &str = "@ada:dummy.example";
const BEN: &str = "@ben:dummy.example";
const CHLOE: &str = "@chloe:dummy.example";
const DEV: &str = "@dev:dummy.example";
const EMMA: &str = "@emma:dummy.example";
const FELIX: &str = "@felix:dummy.example";
const MAKERS: Option<(&str, &str)> = Some(("!makers:dummy.example", "Makers Guild"));
const HOUR: i64 = 60;
const DAY: i64 = 24 * HOUR;

pub const ROOMS: &[Room] = &[
    Room {
        remote_id: "!ada:dummy.example",
        name: "Ada Okafor",
        kind: "direct",
        network: "matrix",
        space: None,
        members: &[ADA],
        encrypted: true,
        muted: false,
        read_minutes_ago: 70,
        history: &[
            said(ADA, 3 * HOUR, "Are we still on for climbing on Saturday?"),
            said(ME, 2 * HOUR + 50, "Yes! 10 at the usual wall?"),
            Said { reactions: &[("👍", 1, false)], ..said(ADA, 2 * HOUR + 45, "Perfect.") },
            said(ADA, 12, "I'll bring the spare harness 🧗"),
        ],
    },
    Room {
        remote_id: "!family:dummy.example",
        name: "Family",
        kind: "group",
        network: "signal",
        space: None,
        members: &[CHLOE, DEV, EMMA],
        encrypted: true,
        muted: false,
        read_minutes_ago: 40,
        history: &[
            said(CHLOE, 2 * HOUR, "Who's coming on Sunday?"),
            Said { reactions: &[("❤️", 2, false)], ..said(DEV, HOUR + 30, "Us two, and the dog") },
            said(ME, HOUR + 10, "Me too!"),
            Said {
                html: Some("Dinner is at <b>7</b>. Bring <i>dessert</i> if you can."),
                ..said(EMMA, 35, "Dinner is at 7. Bring dessert if you can.")
            },
            Said {
                mentions_me: true,
                reply_to: Some(2),
                ..said(CHLOE, 8, "@You could you pick up bread on the way?")
            },
        ],
    },
    Room {
        remote_id: "!ben:dummy.example",
        name: "Ben Hartley",
        kind: "direct",
        network: "whatsapp",
        space: None,
        members: &[BEN],
        encrypted: false,
        muted: false,
        read_minutes_ago: 5 * HOUR,
        history: &[
            said(ME, 6 * HOUR, "How was the trip?"),
            Said {
                attachment: Some(("lighthouse.jpg", "image/jpeg", 2_381_004)),
                ..said(BEN, 4 * HOUR, "Sent you the photos")
            },
            said(BEN, 4 * HOUR - 1, "The one at the lighthouse is my favourite"),
        ],
    },
    Room {
        remote_id: "!general:dummy.example",
        name: "general",
        kind: "channel",
        network: "discord",
        space: MAKERS,
        members: &[ADA, DEV, FELIX],
        encrypted: false,
        muted: false,
        read_minutes_ago: 3 * HOUR,
        history: &[
            said(FELIX, 5 * HOUR, "Workshop is open late on Thursday"),
            said(DEV, 2 * HOUR, "Anyone have a spare soldering tip?"),
            said(ADA, HOUR, "I think there's a box in the cupboard by the laser cutter"),
        ],
    },
    Room {
        remote_id: "!printing:dummy.example",
        name: "3d-printing",
        kind: "channel",
        network: "discord",
        space: MAKERS,
        members: &[DEV, FELIX],
        encrypted: false,
        muted: false,
        read_minutes_ago: 0,
        history: &[Said {
            html: Some(
                "New profile for the PETG spool: <code>0.2 mm</code> layers at <b>240 °C</b>. \
                 Notes are on <a href=\"https://makers.dummy.example/petg\">the wiki</a>.",
            ),
            ..said(
                FELIX,
                DAY,
                "New profile for the PETG spool: 0.2 mm layers at 240 °C. Notes are on the wiki.",
            )
        }],
    },
    Room {
        remote_id: "!felix:dummy.example",
        name: "Felix Moreau",
        kind: "direct",
        network: "telegram",
        space: None,
        members: &[FELIX],
        encrypted: false,
        muted: false,
        read_minutes_ago: 0,
        history: &[
            said(FELIX, DAY + 3 * HOUR, "Did you finish the book?"),
            Said {
                reactions: &[("😂", 1, true)],
                ..said(ME, DAY + 2 * HOUR, "Two chapters left. No spoilers!")
            },
            Said { reply_to: Some(1), ..said(FELIX, DAY + 2 * HOUR - 5, "My lips are sealed") },
        ],
    },
    Room {
        remote_id: "!bookclub:dummy.example",
        name: "Book club",
        kind: "group",
        network: "imessage",
        space: None,
        members: &[EMMA, FELIX, ADA],
        encrypted: true,
        muted: true,
        read_minutes_ago: 0,
        history: &[
            said(EMMA, 3 * DAY, "Next month's pick is up on the list"),
            said(ADA, 2 * DAY, "Ooh, I've wanted to read that one"),
        ],
    },
];

/// What a friend says back to a question.
pub const ANSWERS: &[&str] =
    &["Good question, let me check.", "I think so, yes!", "Not sure. Ask me again tomorrow?", "Definitely."];

/// What a friend says back to anything else.
pub const REPLIES: &[&str] =
    &["Ha, sounds good", "Nice!", "Got it, thanks", "On my way", "That's great news", "👍", "Let's do it"];

/// What friends say out of the blue.
pub const CHATTER: &[&str] = &[
    "Anyone around?",
    "Just saw the funniest dog",
    "Reminder: bring your library books back",
    "Coffee later?",
    "The weather is lovely today",
];

/// Reactions friends leave.
pub const REACTIONS: &[&str] = &["👍", "❤️", "😂", "🎉"];

/// What the user compares to verify the device: some of Matrix's own.
pub const EMOJI: [(&str, &str); 7] = [
    ("\u{1f436}", "Dog"),
    ("\u{1f332}", "Tree"),
    ("\u{1f34e}", "Apple"),
    ("\u{1f3b8}", "Guitar"),
    ("\u{2693}", "Anchor"),
    ("\u{1f680}", "Rocket"),
    ("\u{1f514}", "Bell"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_world_hangs_together() {
        for room in ROOMS {
            for m in room.members {
                assert!(person(m).is_some(), "{} has a stranger {m}", room.name);
            }
            for (i, s) in room.history.iter().enumerate() {
                assert!(
                    s.from == ME || room.members.contains(&s.from),
                    "{}: {} isn't a member",
                    room.name,
                    s.from
                );
                assert!(
                    s.reply_to.is_none_or(|back| back >= 1 && back <= i),
                    "{}: a reply to nothing",
                    room.name
                );
            }
            let times: Vec<i64> = room.history.iter().map(|s| -s.minutes_ago).collect();
            assert!(times.is_sorted(), "{}: history out of order", room.name);
            if room.kind == "direct" {
                assert_eq!(room.members.len(), 1);
            }
        }
    }
}
