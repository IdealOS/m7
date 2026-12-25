//! A pretend Jellyfin server, for development (`jellyfind --fake`) and tests:
//! a library of films and one of a show, each with a plain poster. It takes
//! any address, the user `demo` with the password `demo`, and counts what it's
//! asked, so tests can see what a sync fetched.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::api::{
    Api, Auth, Convert, Error, ImageTags, Item, MediaSource, MediaStream, Page, PlaybackInfo, Report, Result,
    Session, UserData,
};

/// The pretend server's name.
pub const NAME: &str = "Living room";
pub const USER: &str = "demo";
pub const PASSWORD: &str = "demo";
const TOKEN: &str = "fake-token";

/// A pretend server.
pub struct Fake {
    /// The libraries and their items.
    pub library: Mutex<Vec<(Item, Vec<Item>)>>,
    /// The ids of the episodes next up, in order.
    pub next: Mutex<Vec<String>>,
    /// Posters fetched.
    pub posters: AtomicUsize,
    /// Sign-outs.
    pub logouts: AtomicUsize,
    /// What it was asked to convert.
    pub converted: Mutex<Vec<Convert>>,
    /// Whether it converts at all.
    pub converts: std::sync::atomic::AtomicBool,
    /// What it was told of playing.
    pub reports: Mutex<Vec<(Report, serde_json::Value)>>,
}

fn item(id: &str, kind: &str, name: &str) -> Item {
    Item {
        id: id.into(),
        name: Some(name.into()),
        kind: Some(kind.into()),
        image_tags: Some(ImageTags { primary: Some(format!("tag-{id}")) }),
        user_data: Some(UserData::default()),
        date_created: Some("2026-11-01T20:00:00Z".into()),
        ..Item::default()
    }
}

fn film(id: &str, name: &str, year: i64, minutes: i64, overview: &str) -> Item {
    Item {
        production_year: Some(year),
        run_time_ticks: Some(minutes * 60 * 10_000_000),
        overview: Some(overview.into()),
        width: Some(1920),
        height: Some(1080),
        ..item(id, "Movie", name)
    }
}

fn episode(id: &str, season: (&str, i64), n: i64, name: &str) -> Item {
    Item {
        series_id: Some("show".into()),
        series_name: Some("The Lighthouse Keepers".into()),
        season_id: Some(season.0.into()),
        parent_index_number: Some(season.1),
        index_number: Some(n),
        run_time_ticks: Some(42 * 60 * 10_000_000),
        overview: Some(format!("Episode {n} of season {}.", season.1)),
        ..item(id, "Episode", name)
    }
}

impl Fake {
    /// The sample library.
    pub fn sample() -> Fake {
        let movies = Item {
            collection_type: Some("movies".into()),
            ..item("lib-movies", "CollectionFolder", "Movies")
        };
        let shows = Item {
            collection_type: Some("tvshows".into()),
            ..item("lib-shows", "CollectionFolder", "Shows")
        };
        let music =
            Item { collection_type: Some("music".into()), ..item("lib-music", "CollectionFolder", "Music") };
        let mut started =
            film("m2", "Northern Lights", 2021, 96, "A road trip to the top of the world, in an old van.");
        started.user_data = Some(UserData { played: false, playback_position_ticks: 31 * 60 * 10_000_000 });
        let mut watched = film("m3", "The Orchard", 2018, 104, "Three summers on a family farm.");
        watched.user_data = Some(UserData { played: true, playback_position_ticks: 0 });
        let films = vec![
            film("m1", "Harbour Lights", 2019, 112, "A ferry captain's last season on the fjord."),
            started,
            watched,
            film("m4", "Paper Kites", 2023, 88, "Two brothers build kites for a festival by the sea."),
        ];
        let show = Item {
            production_year: Some(2022),
            overview: Some("Keepers of a remote lighthouse, and the ships they watch over.".into()),
            ..item("show", "Series", "The Lighthouse Keepers")
        };
        let season = |id: &str, n: i64| Item {
            series_id: Some("show".into()),
            series_name: Some("The Lighthouse Keepers".into()),
            index_number: Some(n),
            ..item(id, "Season", &format!("Season {n}"))
        };
        let tv = vec![
            show,
            season("s1", 1),
            season("s2", 2),
            episode("e11", ("s1", 1), 1, "First Light"),
            episode("e12", ("s1", 1), 2, "Fog Horn"),
            episode("e13", ("s1", 1), 3, "The Storm"),
            episode("e21", ("s2", 2), 1, "New Keeper"),
        ];
        Fake {
            library: Mutex::new(vec![(movies, films), (shows, tv), (music, Vec::new())]),
            next: Mutex::new(vec!["e11".into()]),
            posters: AtomicUsize::new(0),
            logouts: AtomicUsize::new(0),
            converted: Mutex::new(Vec::new()),
            converts: std::sync::atomic::AtomicBool::new(true),
            reports: Mutex::new(Vec::new()),
        }
    }

    fn check(&self, s: &Session) -> Result<()> {
        if s.token == TOKEN { Ok(()) } else { Err(Error::Denied) }
    }
}

/// A plain picture, coloured by `seed`: a PNG, `w` x `h`.
pub fn poster_png(seed: &str, w: u32, h: u32) -> Vec<u8> {
    let sum = seed.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(u32::from(b)));
    let (r, g, b) =
        ((sum % 160) as u8 + 40, ((sum / 160) % 160) as u8 + 40, ((sum / 25600) % 160) as u8 + 40);
    let mut pixels = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        // Darker towards the bottom.
        let f = 1.0 - 0.5 * y as f32 / h as f32;
        for _ in 0..w {
            pixels.extend([(r as f32 * f) as u8, (g as f32 * f) as u8, (b as f32 * f) as u8]);
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.write_header().expect("a header").write_image_data(&pixels).expect("pixels");
    }
    out
}

impl Api for Fake {
    fn server_name(&self, _address: &str) -> Result<String> {
        Ok(NAME.into())
    }

    fn authenticate(&self, _address: &str, user: &str, password: &str, _device: &str) -> Result<Auth> {
        if user == USER && password == PASSWORD {
            Ok(Auth { token: TOKEN.into(), user_id: "u1".into(), user_name: USER.into() })
        } else {
            Err(Error::Denied)
        }
    }

    fn views(&self, s: &Session) -> Result<Vec<Item>> {
        self.check(s)?;
        Ok(self.library.lock().expect("library").iter().map(|(v, _)| v.clone()).collect())
    }

    fn items(&self, s: &Session, library: &str, start: u32, limit: u32) -> Result<Page> {
        self.check(s)?;
        let lib = self.library.lock().expect("library");
        let items = lib.iter().find(|(v, _)| v.id == library).map(|(_, i)| i.clone()).unwrap_or_default();
        let total = items.len() as u32;
        let page = items.into_iter().skip(start as usize).take(limit as usize).collect();
        Ok(Page { items: page, total_record_count: total })
    }

    fn next_up(&self, s: &Session) -> Result<Vec<Item>> {
        self.check(s)?;
        let next = self.next.lock().expect("next").clone();
        let lib = self.library.lock().expect("library");
        let find = |id: &String| lib.iter().flat_map(|(_, items)| items).find(|i| &i.id == id).cloned();
        Ok(next.iter().filter_map(find).collect())
    }

    fn poster(&self, s: &Session, id: &str, _tag: &str, _height: u32) -> Result<Vec<u8>> {
        self.check(s)?;
        self.posters.fetch_add(1, Ordering::Relaxed);
        let episode = id.starts_with('e');
        Ok(if episode { poster_png(id, 32, 18) } else { poster_png(id, 20, 30) })
    }

    fn logout(&self, s: &Session) -> Result<()> {
        self.check(s)?;
        self.logouts.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Films are H.264 in MP4 with AAC sound, but Paper Kites is 4K HDR HEVC; episodes
    /// are H.264 in Matroska with AC-3 sound. Northern Lights has sound in Norwegian
    /// too, and subtitles.
    fn playback_info(&self, s: &Session, id: &str) -> Result<PlaybackInfo> {
        self.check(s)?;
        let stream = |kind: &str, codec: &str, index: i64, size: Option<(i64, i64)>| MediaStream {
            kind: Some(kind.into()),
            codec: Some(codec.into()),
            width: size.map(|s| s.0),
            height: size.map(|s| s.1),
            index,
            is_default: true,
            ..MediaStream::default()
        };
        let named = |title: &str, m: MediaStream| MediaStream {
            display_title: Some(title.into()),
            is_default: false,
            ..m
        };
        let (container, video, sound) = match id {
            "m4" => {
                let hevc = stream("Video", "hevc", 0, Some((3840, 2160)));
                ("mkv", MediaStream { video_range: Some("HDR".into()), ..hevc }, "eac3")
            }
            _ if id.starts_with('e') => ("mkv", stream("Video", "h264", 0, Some((1280, 720))), "ac3"),
            _ => ("mov,mp4,m4a,3gp,3g2,mj2", stream("Video", "h264", 0, Some((1920, 1080))), "aac"),
        };
        let mut media_streams = vec![video, stream("Audio", sound, 1, None)];
        if id == "m2" {
            media_streams[1].display_title = Some("English - AAC - Stereo".into());
            media_streams.push(named("Norwegian - AAC - Stereo", stream("Audio", "aac", 2, None)));
            media_streams.push(named("English - SUBRIP", stream("Subtitle", "subrip", 3, None)));
        }
        Ok(PlaybackInfo {
            media_sources: vec![MediaSource {
                id: format!("ms-{id}"),
                container: Some(container.into()),
                size: Some(1_500_000_000),
                run_time_ticks: Some(60_000_000_000),
                media_streams,
                default_audio_stream_index: Some(1),
                transcoding_url: None,
                ..MediaSource::default()
            }],
            play_session_id: Some(format!("ps-{id}")),
            error_code: None,
        })
    }

    fn convert(&self, s: &Session, id: &str, c: &Convert) -> Result<PlaybackInfo> {
        let mut info = self.playback_info(s, id)?;
        self.converted.lock().expect("converted").push(c.clone());
        if self.converts.load(Ordering::Relaxed) {
            info.media_sources[0].transcoding_url =
                Some(format!("/videos/{id}/master.m3u8?api_key={TOKEN}&PlaySessionId=pc-{id}"));
            info.play_session_id = Some(format!("pc-{id}"));
        } else {
            info.error_code = Some("NotAllowed".into());
        }
        Ok(info)
    }

    fn report(&self, s: &Session, what: Report, body: &serde_json::Value) -> Result<()> {
        self.check(s)?;
        self.reports.lock().expect("reports").push((what, body.clone()));
        Ok(())
    }
}
