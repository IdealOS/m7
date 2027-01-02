//! Reading Bluesky's `app.bsky.feed.getTimeline` answer into the plain posts
//! apps show ([`FeedPost`]). Bluesky's views are big and change; this reads
//! the parts the Social app uses and leaves out anything it can't make sense
//! of, rather than failing the page.

use protocol::social::{Author, FeedImage, FeedPost, LinkCard, Quote, TimelinePage};
use serde_json::Value;

use crate::bluesky::post_url;
use crate::thumbs;

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn count(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// An author view (`app.bsky.actor.defs#profileViewBasic`).
fn author(v: &Value) -> Option<Author> {
    let handle = v.get("handle")?.as_str()?.to_string();
    let name = v.get("displayName").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty());
    Some(Author { handle, name: name.map(str::to_string) })
}

/// An RFC 3339 time as ms since the epoch; 0 if it isn't one.
fn millis(s: &str) -> i64 {
    s.parse::<jiff::Timestamp>().map(|t| t.as_millisecond()).unwrap_or(0)
}

/// A quoted record's view (`app.bsky.embed.record#view`'s `record`).
fn quote(record: &Value) -> Option<Quote> {
    let kind = record.get("$type")?.as_str()?;
    Some(match kind {
        "app.bsky.embed.record#viewRecord" => Quote {
            author: record.get("author").and_then(author),
            text: record.get("value").map(|v| text(v, "text")).unwrap_or_default(),
        },
        "app.bsky.embed.record#viewNotFound" => Quote { author: None, text: "Deleted post".into() },
        "app.bsky.embed.record#viewBlocked" => Quote { author: None, text: "Blocked post".into() },
        "app.bsky.embed.record#viewDetached" => Quote { author: None, text: "Removed by its author".into() },
        // A quoted feed, list or starter pack: not a post.
        _ => return None,
    })
}

/// A picture's view, or (`video`) a video's, whose picture is at `thumb`.
fn image(v: &Value, thumb: &str, video: bool) -> FeedImage {
    let side = |key| {
        let n = v.get("aspectRatio")?.get(key)?.as_u64()?;
        u32::try_from(n).ok().filter(|n| *n > 0)
    };
    let shape = side("width").zip(side("height"));
    FeedImage {
        alt: text(v, "alt"),
        thumb: v.get(thumb).and_then(Value::as_str).and_then(thumbs::address),
        width: shape.map(|(w, _)| w),
        height: shape.map(|(_, h)| h),
        video,
    }
}

/// What an embed view adds to `post`: pictures, a link card, a quote.
fn embed(e: &Value, post: &mut FeedPost) {
    match e.get("$type").and_then(Value::as_str).unwrap_or_default() {
        "app.bsky.embed.images#view" => {
            let images = e.get("images").and_then(Value::as_array).cloned().unwrap_or_default();
            post.images = images.iter().map(|i| image(i, "thumb", false)).collect();
        }
        "app.bsky.embed.video#view" => post.images = vec![image(e, "thumbnail", true)],
        "app.bsky.embed.external#view" => {
            if let Some(x) = e.get("external") {
                post.link = Some(LinkCard {
                    url: text(x, "uri"),
                    title: text(x, "title"),
                    description: text(x, "description"),
                });
            }
        }
        "app.bsky.embed.record#view" => post.quote = e.get("record").and_then(quote),
        "app.bsky.embed.recordWithMedia#view" => {
            post.quote = e.get("record").and_then(|r| r.get("record")).and_then(quote);
            if let Some(media) = e.get("media") {
                embed(media, post);
            }
        }
        _ => {}
    }
}

/// One feed item (`app.bsky.feed.defs#feedViewPost`); `None` if it's no post.
fn item(v: &Value) -> Option<FeedPost> {
    let p = v.get("post")?;
    let uri = p.get("uri")?.as_str()?.to_string();
    let by = author(p.get("author")?)?;
    let record = p.get("record").cloned().unwrap_or(Value::Null);
    let date = millis(&text(&record, "createdAt"));
    let mut post = FeedPost {
        url: post_url(&by.handle, &uri),
        uri,
        author: by,
        text: text(&record, "text"),
        date: if date != 0 { date } else { millis(&text(p, "indexedAt")) },
        replies: count(p, "replyCount"),
        reposts: count(p, "repostCount"),
        likes: count(p, "likeCount"),
        reposted_by: None,
        reply_to: None,
        images: Vec::new(),
        link: None,
        quote: None,
    };
    if let Some(e) = p.get("embed") {
        embed(e, &mut post);
    }
    if let Some(r) = v.get("reason")
        && r.get("$type").and_then(Value::as_str) == Some("app.bsky.feed.defs#reasonRepost")
    {
        post.reposted_by = r.get("by").and_then(author);
    }
    post.reply_to =
        v.get("reply").and_then(|r| r.get("parent")).and_then(|p| p.get("author")).and_then(author);
    Some(post)
}

/// A `getTimeline` answer as a page of posts.
pub fn page(v: &Value) -> TimelinePage {
    let feed = v.get("feed").and_then(Value::as_array).cloned().unwrap_or_default();
    TimelinePage {
        posts: feed.iter().filter_map(item).collect(),
        cursor: v.get("cursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_string),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// A timeline page like Bluesky's: a plain post with a link card, a
    /// repost of a post with pictures, a reply quoting a post, and an oddity.
    pub fn sample() -> Value {
        json!({
            "cursor": "c2",
            "feed": [
                {"post": {
                    "uri": "at://did:plc:bob/app.bsky.feed.post/3a",
                    "author": {"did": "did:plc:bob", "handle": "bob.example", "displayName": "Bob "},
                    "record": {"$type": "app.bsky.feed.post", "text": "Read this", "createdAt": "2026-12-11T15:00:00.000Z"},
                    "embed": {"$type": "app.bsky.embed.external#view",
                              "external": {"uri": "https://x.example/a", "title": "A", "description": "About A"}},
                    "replyCount": 2, "repostCount": 1, "likeCount": 9, "indexedAt": "2026-12-11T15:00:01.000Z"}},
                {"post": {
                    "uri": "at://did:plc:cat/app.bsky.feed.post/3b",
                    "author": {"did": "did:plc:cat", "handle": "cat.example", "displayName": ""},
                    "record": {"text": "Snow!", "createdAt": "not a time"},
                    "embed": {"$type": "app.bsky.embed.images#view",
                              "images": [
                                  {"thumb": "https://cdn.bsky.app/img/feed_thumbnail/plain/did:plc:cat/t", "alt": "Snowy street",
                                   "aspectRatio": {"width": 4000, "height": 3000}},
                                  {"thumb": "https://cdn.example/u", "aspectRatio": {"width": 0, "height": 3}}]},
                    "indexedAt": "2026-12-11T14:00:00Z"},
                 "reason": {"$type": "app.bsky.feed.defs#reasonRepost", "by": {"handle": "bob.example", "displayName": "Bob"}}},
                {"post": {
                    "uri": "at://did:plc:dan/app.bsky.feed.post/3c",
                    "author": {"handle": "dan.example"},
                    "record": {"text": "Agreed", "createdAt": "2026-12-11T13:00:00Z"},
                    "embed": {"$type": "app.bsky.embed.recordWithMedia#view",
                              "record": {"record": {"$type": "app.bsky.embed.record#viewRecord",
                                                    "author": {"handle": "eve.example", "displayName": "Eve"},
                                                    "value": {"text": "Hot take"}}},
                              "media": {"$type": "app.bsky.embed.images#view", "images": [{"alt": "Chart"}]}}},
                 "reply": {"parent": {"author": {"handle": "eve.example", "displayName": "Eve"}}}},
                {"post": {"uri": "at://x"}},
                {"notAPost": true}
            ]
        })
    }

    #[test]
    fn a_page_reads_the_parts_the_app_shows() {
        let p = page(&sample());
        assert_eq!(p.cursor.as_deref(), Some("c2"));
        assert_eq!(p.posts.len(), 3, "posts without authors are left out");
        let a = &p.posts[0];
        assert_eq!(a.author, Author { handle: "bob.example".into(), name: Some("Bob".into()) });
        assert_eq!(a.url, "https://bsky.app/profile/bob.example/post/3a");
        assert_eq!(a.date, millis("2026-12-11T15:00:00Z"));
        assert_eq!((a.replies, a.reposts, a.likes), (2, 1, 9));
        assert_eq!(a.link.as_ref().unwrap().title, "A");
        let b = &p.posts[1];
        assert_eq!(b.author.name, None, "a blank display name is none");
        assert_eq!(b.date, millis("2026-12-11T14:00:00Z"), "indexedAt when createdAt is no time");
        let street = FeedImage {
            alt: "Snowy street".into(),
            thumb: Some("https://cdn.bsky.app/img/feed_thumbnail/plain/did:plc:cat/t@jpeg".into()),
            width: Some(4000),
            height: Some(3000),
            video: false,
        };
        assert_eq!(b.images, vec![street, FeedImage::default()], "an address elsewhere isn't given");
        assert_eq!(b.reposted_by.as_ref().unwrap().handle, "bob.example");
        let c = &p.posts[2];
        assert_eq!(c.reply_to.as_ref().unwrap().handle, "eve.example");
        assert_eq!(c.quote.as_ref().unwrap().text, "Hot take");
        assert_eq!(c.images[0].alt, "Chart", "media beside a quote");
    }

    #[test]
    fn a_video_gives_its_picture() {
        let at = "https://video.bsky.app/watch/did/cid/thumbnail.jpg";
        let v = json!({"$type": "app.bsky.embed.video#view", "thumbnail": at, "alt": "Waves",
                       "aspectRatio": {"width": 1080, "height": 1620}});
        let i = image(&v, "thumbnail", true);
        assert_eq!((i.thumb.as_deref(), i.video, i.width), (Some(at), true, Some(1080)));
    }

    #[test]
    fn gone_quotes_say_so_and_an_empty_answer_is_an_empty_page() {
        assert_eq!(
            quote(&json!({"$type": "app.bsky.embed.record#viewNotFound"})).unwrap().text,
            "Deleted post"
        );
        assert!(quote(&json!({"$type": "app.bsky.feed.defs#generatorView"})).is_none());
        assert_eq!(page(&json!({"cursor": ""})), TimelinePage { posts: vec![], cursor: None });
    }

    #[test]
    fn the_pretend_timeline_reads_whole() {
        let p = page(&crate::fake::timeline());
        assert_eq!(p.posts.len(), 3);
        assert!(p.posts[0].link.is_some() && p.posts[1].reposted_by.is_some() && p.posts[2].quote.is_some());
    }
}
