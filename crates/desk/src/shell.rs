//! The shell: the top bar's launcher, workspace indicator, media control and clock.
//!
//! It lives in the compositor (it needs to launch apps, which only system services
//! may ask session to do, and it must stay above every window). It draws into the
//! demo scene's top bar: an "Apps" button that opens a menu of installed apps,
//! one button per workspace with the current one highlighted (hidden for now; see
//! `SHOW_WORKSPACES`), the media control
//! (previous, play or pause, next, and what's playing; see [`crate::media`]), the
//! frame-time readout, the screen-sharing indicator (shown only while sharing is
//! on; a press stops it; see [`crate::sharing`]), the microphone sign (shown only while
//! something records from it, with its name; a press opens Settings at Permissions), an entry for each window
//! minimized on the workspace shown (a press restores it), the battery on a device
//! with one (see [`crate::battery`]), and a clock.

use protocol::{NodeId, NodeKind, SceneOp};
use serde_json::{Value, json};

use crate::battery;
use crate::demo::{HUD, TOP_BAR};
use crate::media::{self, Shown};
use crate::scene::{ROOT, Rect, Scene};

/// How many workspaces there are.
pub const WORKSPACES: u32 = 4;
/// Whether the bar shows a button per workspace. Off for now: with no way to
/// move a window to another workspace but a shortcut, the buttons mostly lead to
/// empty screens. The shortcuts still switch workspaces.
const SHOW_WORKSPACES: bool = false;
/// The top bar's height.
pub const BAR_HEIGHT: f32 = 30.0;

const TITLE: NodeId = 12;
pub const LAUNCHER: NodeId = 13;
const FIRST_WORKSPACE: NodeId = 14;
const CLOCK: NodeId = 20;
const PREVIOUS: NodeId = 21;
const PLAY: NodeId = 22;
const NEXT: NodeId = 23;
const PLAYING: NodeId = 24;
pub(crate) const SHARING: NodeId = 25;
/// The sharing indicator's width; it sits left of the frame-time readout.
const SHARING_W: f32 = 150.0;
/// The notice that backups need looking at; left of the sharing indicator.
const BACKUP: NodeId = 32;
const BACKUP_W: f32 = 130.0;
/// The notice that the disk is nearly full; left of the backup notice's place.
const DISK: NodeId = 34;
const DISK_W: f32 = 130.0;
/// The battery, left of the clock. What's left of it moves over, only while it's there.
const BATTERY: NodeId = 35;
const BATTERY_W: f32 = 72.0;
/// The sign that the microphone is on; next to the frame-time readout. What's left of it
/// moves over, only while it's there.
pub(crate) const LISTENING: NodeId = 36;
const LISTENING_W: f32 = 150.0;
/// The strip along the edge that leads back to the computer in control, and how wide.
pub(crate) const WAY_BACK: NodeId = 33;
pub(crate) const WAY_BACK_W: f32 = 4.0;
/// The media control's nodes, in order along the bar.
const MEDIA: [NodeId; 4] = [PREVIOUS, PLAY, NEXT, PLAYING];
/// Where the media control starts: after the workspace buttons, or the launcher
/// with none.
const MEDIA_X: f32 = if SHOW_WORKSPACES { 220.0 } else { 84.0 };
/// The first minimized window's entry; the rest follow.
const FIRST_MINIMIZED: NodeId = 26;
/// The most minimized windows with entries.
pub const MAX_MINIMIZED: usize = 6;
/// A minimized window's entry's width, and the gap between entries.
const MINIMIZED_W: f32 = 120.0;
const MINIMIZED_GAP: f32 = 4.0;

/// What a press on the bar asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Launcher,
    Workspace(u32),
    Media(media::Action),
    StopSharing,
    /// Open Settings at Backup.
    Backup,
    /// Open Settings at Storage.
    Storage,
    /// Open Settings at Permissions, which has who may use the microphone.
    Permissions,
    /// Show more about the battery.
    Battery,
    /// Restore this minimized window (a root child).
    Restore(NodeId),
}

fn props(v: Value) -> protocol::Props {
    v.as_object().expect("props are objects").clone()
}

fn add(scene: &mut Scene, id: NodeId, kind: NodeKind, p: Value) {
    if scene.node(id).is_none() {
        scene.apply(SceneOp::Create { id, kind, props: props(p) });
        scene.apply(SceneOp::Insert { parent: TOP_BAR, child: id, index: usize::MAX });
    } else {
        scene.apply(SceneOp::Set { id, props: props(p) });
    }
}

/// Put the shell into the top bar (once the demo scene has made it), for a
/// screen `w` wide.
pub fn install(scene: &mut Scene, w: f32, workspace: u32) {
    if scene.node(TOP_BAR).is_none() {
        // No demo scene: a bar of its own.
        scene.apply(SceneOp::Create {
            id: TOP_BAR,
            kind: NodeKind::Group,
            props: props(json!({"w": w, "h": BAR_HEIGHT})),
        });
        scene.apply(SceneOp::Insert { parent: ROOT, child: TOP_BAR, index: usize::MAX });
        add(scene, 10, NodeKind::Rect, json!({"w": w, "h": BAR_HEIGHT, "color": "$bar"}));
    }
    if scene.node(TITLE).is_some() {
        scene.apply(SceneOp::Set { id: TITLE, props: props(json!({"hidden": true})) });
    }
    add(
        scene,
        LAUNCHER,
        NodeKind::Button,
        json!({"x": 8, "y": 3, "w": 64, "h": 24, "label": "Apps", "size": 13}),
    );
    for n in 0..WORKSPACES {
        add(
            scene,
            FIRST_WORKSPACE + n as NodeId,
            NodeKind::Button,
            json!({"x": 84.0 + n as f32 * 30.0, "y": 3, "w": 26, "h": 24, "label": (n + 1).to_string(), "size": 12,
                "hidden": !SHOW_WORKSPACES}),
        );
    }
    let button = |x: f32, w: f32, icon: &str| json!({"x": x, "y": 3, "w": w, "h": 24, "icon": icon, "size": 12, "hidden": true});
    add(scene, PREVIOUS, NodeKind::Button, button(MEDIA_X, 30.0, "skip-back"));
    add(scene, PLAY, NodeKind::Button, button(MEDIA_X + 34.0, 30.0, "play"));
    add(scene, NEXT, NodeKind::Button, button(MEDIA_X + 68.0, 30.0, "skip-forward"));
    add(
        scene,
        PLAYING,
        NodeKind::Text,
        json!({"x": MEDIA_X + 108.0, "y": 7, "w": 340, "h": 18, "text": "", "size": 13, "color": "$text", "hidden": true}),
    );
    add(
        scene,
        SHARING,
        NodeKind::Button,
        json!({"y": 3, "w": SHARING_W, "h": 24, "label": "", "size": 12, "class": "primary", "hidden": true}),
    );
    add(
        scene,
        BACKUP,
        NodeKind::Button,
        json!({"y": 3, "w": BACKUP_W, "h": 24, "label": "Check backups", "icon": "circle-alert", "size": 12, "hidden": true}),
    );
    add(
        scene,
        DISK,
        NodeKind::Button,
        json!({"y": 3, "w": DISK_W, "h": 24, "label": "Disk almost full", "icon": "circle-alert", "size": 12, "hidden": true}),
    );
    add(
        scene,
        CLOCK,
        NodeKind::Text,
        json!({"x": w - 62.0, "y": 7, "w": 54, "h": 18, "text": "", "size": 13, "weight": "bold", "color": "$text", "align": "center"}),
    );
    add(
        scene,
        BATTERY,
        NodeKind::Button,
        json!({"x": w - 66.0 - BATTERY_W, "y": 3, "w": BATTERY_W, "h": 24, "label": "", "size": 13, "hidden": true}),
    );
    add(
        scene,
        LISTENING,
        NodeKind::Button,
        json!({"y": 3, "w": LISTENING_W, "h": 24, "label": "", "icon": "mic", "size": 12, "class": "primary", "hidden": true}),
    );
    place(scene, w);
    set_workspace(scene, workspace);
}

/// How much of the bar's right end the battery takes.
fn battery_space(scene: &Scene) -> f32 {
    if shown(scene, BATTERY) { BATTERY_W + 4.0 } else { 0.0 }
}

/// How much of the bar the microphone sign takes.
fn listening_space(scene: &Scene) -> f32 {
    if shown(scene, LISTENING) { LISTENING_W + 4.0 } else { 0.0 }
}

/// Put what's left of the battery in its place, on a bar `w` wide.
fn place(scene: &mut Scene, w: f32) {
    let edge = w - battery_space(scene);
    let right = edge - listening_space(scene);
    for (id, x) in [
        (HUD, edge - 390.0),
        (LISTENING, edge - 400.0 - LISTENING_W),
        (SHARING, right - 400.0 - SHARING_W),
        (BACKUP, right - 404.0 - SHARING_W - BACKUP_W),
        (DISK, right - 408.0 - SHARING_W - BACKUP_W - DISK_W),
    ] {
        if scene.node(id).is_some() {
            scene.apply(SceneOp::Set { id, props: props(json!({"x": x})) });
        }
    }
}

/// Show the battery, on a bar `w` wide, or hide it with `None`.
pub fn set_battery(scene: &mut Scene, w: f32, battery: Option<battery::Shown>) {
    if scene.node(BATTERY).is_none() {
        return;
    }
    let was = shown(scene, BATTERY);
    let p = match battery {
        Some(b) => {
            json!({"hidden": false, "label": format!("{}%", b.percent), "icon": b.icon, "class": b.class})
        }
        None => json!({"hidden": true}),
    };
    scene.apply(SceneOp::Set { id: BATTERY, props: props(p) });
    if was != battery.is_some() {
        place(scene, w);
    }
}

/// Show the microphone sign with `label`, on a bar `w` wide, or hide it with `None`.
pub fn set_listening(scene: &mut Scene, w: f32, label: Option<&str>) {
    if scene.node(LISTENING).is_none() {
        return;
    }
    let was = shown(scene, LISTENING);
    let p = match label {
        Some(l) => json!({"hidden": false, "label": l}),
        None => json!({"hidden": true}),
    };
    scene.apply(SceneOp::Set { id: LISTENING, props: props(p) });
    if was != label.is_some() {
        place(scene, w);
    }
}

/// Highlight workspace `n`'s button.
pub fn set_workspace(scene: &mut Scene, n: u32) {
    for i in 0..WORKSPACES {
        let current = i + 1 == n;
        // The current one is a primary button: the accent, with hover and pressed shades.
        let p = json!({"class": if current { "primary" } else { "" }});
        scene.apply(SceneOp::Set { id: FIRST_WORKSPACE + i as NodeId, props: props(p) });
    }
}

/// Show `text` (such as `14:05`) as the time.
pub fn set_clock(scene: &mut Scene, text: &str) {
    if scene.node(CLOCK).and_then(|n| n.props.get("text")).and_then(Value::as_str) != Some(text) {
        scene.apply(SceneOp::Set { id: CLOCK, props: props(json!({"text": text})) });
    }
}

/// Show what's playing (and a pause button while it plays), or hide the media
/// control with `None`. Only what changed is set.
pub fn set_media(scene: &mut Scene, shown: Option<&Shown>) {
    let hidden = shown.is_none();
    for id in MEDIA {
        if scene.node(id).is_some_and(|n| n.props.get("hidden").and_then(Value::as_bool) != Some(hidden)) {
            scene.apply(SceneOp::Set { id, props: props(json!({"hidden": hidden})) });
        }
    }
    let Some(s) = shown else { return };
    let icon = if s.playing { "pause" } else { "play" };
    for (id, key, value) in [(PLAY, "icon", json!(icon)), (PLAYING, "text", json!(s.text))] {
        if scene.node(id).is_some_and(|n| n.props.get(key) != Some(&value)) {
            scene.apply(SceneOp::Set { id, props: props(json!({key: value})) });
        }
    }
}

/// Show the sharing indicator with `label`, or hide it with `None`.
pub fn set_sharing(scene: &mut Scene, label: Option<&str>) {
    let p = match label {
        Some(l) => json!({"hidden": false, "label": l}),
        None => json!({"hidden": true}),
    };
    if scene.node(SHARING).is_some() {
        scene.apply(SceneOp::Set { id: SHARING, props: props(p) });
    }
}

/// Mark `strip` of the screen as the way back to the computer in control, over
/// every window, or take the mark away with `None`.
pub fn set_way_back(scene: &mut Scene, strip: Option<Rect>) {
    match strip {
        Some(r) if scene.node(TOP_BAR).is_some() => {
            let p = json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h, "color": "$accent"});
            add(scene, WAY_BACK, NodeKind::Rect, p);
        }
        _ if scene.node(WAY_BACK).is_some() => scene.apply(SceneOp::Destroy { id: WAY_BACK }),
        _ => {}
    }
}

/// Show the notice that backups need looking at, or hide it.
pub fn set_backup_notice(scene: &mut Scene, show: bool) {
    if scene.node(BACKUP).is_some() && shown(scene, BACKUP) != show {
        scene.apply(SceneOp::Set { id: BACKUP, props: props(json!({"hidden": !show})) });
    }
}

/// Show the notice that the disk is nearly full, or hide it.
pub fn set_disk_notice(scene: &mut Scene, show: bool) {
    if scene.node(DISK).is_some() && shown(scene, DISK) != show {
        scene.apply(SceneOp::Set { id: DISK, props: props(json!({"hidden": !show})) });
    }
}

fn shown(scene: &Scene, id: NodeId) -> bool {
    scene.node(id).is_some_and(|n| n.props.get("hidden").and_then(Value::as_bool) != Some(true))
}

/// Show an entry for each of `windows` (minimized windows' frames, and titles),
/// up to [`MAX_MINIMIZED`], in a row ending left of the sharing indicator (and of
/// the backup notice, while it's there), on a bar `w` wide. Entries for windows no longer given go.
pub fn set_minimized(scene: &mut Scene, w: f32, windows: &[(NodeId, String)]) {
    if scene.node(TOP_BAR).is_none() {
        return;
    }
    let shown = windows.len().min(MAX_MINIMIZED);
    // The disk notice is left of the backup notice's place, taken or not.
    let notice = if scene.node(DISK).is_some() && self::shown(scene, DISK) {
        BACKUP_W + DISK_W + 8.0
    } else if scene.node(BACKUP).is_some() && self::shown(scene, BACKUP) {
        BACKUP_W + 4.0
    } else {
        0.0
    };
    let right = w - battery_space(scene) - listening_space(scene) - 404.0 - SHARING_W - notice;
    for (i, (frame, title)) in windows.iter().take(shown).enumerate() {
        let x = right - (shown - i) as f32 * (MINIMIZED_W + MINIMIZED_GAP);
        add(
            scene,
            FIRST_MINIMIZED + i as NodeId,
            NodeKind::Button,
            json!({"x": x, "y": 3, "w": MINIMIZED_W, "h": 24, "label": title, "size": 12, "_window": frame}),
        );
    }
    for i in shown..MAX_MINIMIZED {
        scene.apply(SceneOp::Destroy { id: FIRST_MINIMIZED + i as NodeId });
    }
}

/// Where minimized window `frame`'s entry is on screen, if it has one.
pub fn minimized_rect(scene: &Scene, frame: NodeId) -> Option<Rect> {
    (0..MAX_MINIMIZED as NodeId).map(|i| FIRST_MINIMIZED + i).find_map(|id| {
        let n = scene.node(id)?;
        (n.props.get("_window").and_then(Value::as_u64) == Some(frame))
            .then(|| scene.local_rect(id))
            .flatten()
    })
}

/// What a press at (`x`, `y`) on the bar asks for, if anything.
pub fn press(scene: &Scene, x: f32, y: f32) -> Option<Action> {
    if y >= BAR_HEIGHT {
        return None;
    }
    let hit = |id: NodeId| scene.local_rect(id).is_some_and(|r: Rect| r.contains(x, y));
    if hit(LAUNCHER) {
        return Some(Action::Launcher);
    }
    let shown = |id: NodeId| shown(scene, id);
    if shown(SHARING) && hit(SHARING) {
        return Some(Action::StopSharing);
    }
    if shown(LISTENING) && hit(LISTENING) {
        return Some(Action::Permissions);
    }
    if shown(BACKUP) && hit(BACKUP) {
        return Some(Action::Backup);
    }
    if shown(DISK) && hit(DISK) {
        return Some(Action::Storage);
    }
    if shown(BATTERY) && hit(BATTERY) {
        return Some(Action::Battery);
    }
    for id in (0..MAX_MINIMIZED as NodeId).map(|i| FIRST_MINIMIZED + i) {
        if hit(id)
            && let Some(frame) = scene.node(id).and_then(|n| n.props.get("_window")).and_then(Value::as_u64)
        {
            return Some(Action::Restore(frame));
        }
    }
    for (id, action) in [
        (PREVIOUS, media::Action::Previous),
        (PLAY, media::Action::Toggle),
        (NEXT, media::Action::Next),
        (PLAYING, media::Action::Open),
    ] {
        if shown(id) && hit(id) {
            return Some(Action::Media(action));
        }
    }
    (0..WORKSPACES)
        .map(|n| FIRST_WORKSPACE + n as NodeId)
        .position(|id| shown(id) && hit(id))
        .map(|n| Action::Workspace(n as u32 + 1))
}

/// Where the launcher button is, to open its menu under it.
pub fn launcher_rect(scene: &Scene) -> Rect {
    scene.local_rect(LAUNCHER).unwrap_or(Rect { x: 8.0, y: 3.0, w: 64.0, h: 24.0 })
}

/// The time of day as `HH:MM`, in `zone` (the `time.zone` setting's), or the
/// device's own local time without one.
pub fn clock_text(now: std::time::SystemTime, zone: Option<&jiff::tz::TimeZone>) -> String {
    let secs = now.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let local = secs + utc_offset(now, zone);
    let minutes = local.div_euclid(60);
    format!("{:02}:{:02}", minutes.div_euclid(60).rem_euclid(24), minutes.rem_euclid(60))
}

/// The time zone called `name` (an IANA name, such as `Europe/Paris`), from
/// jiff's built-in copy of the database, as app-host's Intl does. Never the
/// system's zoneinfo: on the device image its regions are symlinks (`Europe` to
/// `posix/Europe`), which jiff takes for files, so it finds no zone in them.
pub fn zone_named(name: &str) -> Option<jiff::tz::TimeZone> {
    static ZONES: std::sync::OnceLock<jiff::tz::TimeZoneDatabase> = std::sync::OnceLock::new();
    match ZONES.get_or_init(jiff::tz::TimeZoneDatabase::bundled).get(name) {
        Ok(z) => Some(z),
        Err(e) => {
            log::warn!("shell: no time zone {name:?}, showing the device's own: {e}");
            None
        }
    }
}

/// The offset from UTC at `now` of `zone`, or of the device's own time zone
/// without one, in seconds.
pub fn utc_offset(now: std::time::SystemTime, zone: Option<&jiff::tz::TimeZone>) -> i64 {
    let secs = now.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    zone.map_or_else(|| local_offset(secs), |z| zone_offset(z, secs))
}

/// `zone`'s offset from UTC at `secs`, in seconds.
fn zone_offset(zone: &jiff::tz::TimeZone, secs: i64) -> i64 {
    jiff::Timestamp::from_second(secs).map_or(0, |t| i64::from(zone.to_offset(t).seconds()))
}

/// The local time zone's offset from UTC at `secs`, in seconds.
fn local_offset(secs: i64) -> i64 {
    // SAFETY: localtime_r writes only into `tm`, which outlives the call.
    unsafe {
        let t: libc::time_t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() { 0 } else { tm.tm_gmtoff as i64 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn the_bar_has_a_launcher_workspaces_and_a_clock() {
        let mut scene = Scene::new();
        scene.apply_all(demo::build(1280.0, 800.0, 2));
        install(&mut scene, 1280.0, 1);
        assert_eq!(press(&scene, 20.0, 15.0), Some(Action::Launcher));
        let second = if SHOW_WORKSPACES { Some(Action::Workspace(2)) } else { None };
        assert_eq!(press(&scene, 84.0 + 30.0 + 5.0, 15.0), second, "workspace buttons only while shown");
        assert_eq!(scene.node(FIRST_WORKSPACE).unwrap().props["hidden"], !SHOW_WORKSPACES);
        assert_eq!(press(&scene, 600.0, 15.0), None);
        assert_eq!(press(&scene, 20.0, 40.0), None, "below the bar");
        set_workspace(&mut scene, 3);
        assert_eq!(scene.node(FIRST_WORKSPACE + 2).unwrap().props["class"], "primary");
        assert_eq!(scene.node(FIRST_WORKSPACE).unwrap().props["class"], "");
        set_clock(&mut scene, "09:41");
        assert_eq!(scene.node(CLOCK).unwrap().props["text"], "09:41");
        assert_eq!(press(&scene, MEDIA_X + 40.0, 15.0), None, "the media control hides with nothing queued");
        let t = clock_text(std::time::SystemTime::now(), None);
        assert_eq!(t.len(), 5);
        assert_eq!(&t[2..3], ":");
    }

    #[test]
    fn the_clock_shows_the_chosen_time_zone() {
        // 2026-07-01 12:00 UTC: summer in both.
        let noon = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_782_907_200);
        let la = zone_named("America/Los_Angeles").expect("the built-in database");
        let kolkata = zone_named("Asia/Kolkata").unwrap();
        assert_eq!(clock_text(noon, Some(&la)), "05:00");
        assert_eq!(clock_text(noon, Some(&kolkata)), "17:30");
        assert_eq!(clock_text(noon, Some(&jiff::tz::TimeZone::UTC)), "12:00");
        assert!(zone_named("Nowhere/Atlantis").is_none());
        assert!(zone_named("../../etc/passwd").is_none());
    }

    #[test]
    fn the_media_control_shows_whats_playing() {
        let mut scene = Scene::new();
        scene.apply_all(demo::build(1280.0, 800.0, 0));
        install(&mut scene, 1280.0, 1);
        let playing = Shown { playing: true, text: "Shadowboxer — Fiona Apple".into() };
        set_media(&mut scene, Some(&playing));
        assert_eq!(scene.node(PLAYING).unwrap().props["text"], "Shadowboxer — Fiona Apple");
        assert_eq!(scene.node(PLAY).unwrap().props["icon"], "pause", "a pause button while playing");
        assert_eq!(press(&scene, MEDIA_X + 10.0, 15.0), Some(Action::Media(media::Action::Previous)));
        assert_eq!(press(&scene, MEDIA_X + 45.0, 15.0), Some(Action::Media(media::Action::Toggle)));
        assert_eq!(press(&scene, MEDIA_X + 80.0, 15.0), Some(Action::Media(media::Action::Next)));
        assert_eq!(press(&scene, MEDIA_X + 150.0, 15.0), Some(Action::Media(media::Action::Open)));
        set_media(&mut scene, Some(&Shown { playing: false, ..playing }));
        assert_eq!(scene.node(PLAY).unwrap().props["icon"], "play");
        set_media(&mut scene, None);
        assert_eq!(press(&scene, MEDIA_X + 45.0, 15.0), None, "hidden again");
        assert_eq!(scene.node(PLAYING).unwrap().props["hidden"], true);
    }

    #[test]
    fn minimized_windows_have_entries_that_restore_them() {
        let mut scene = Scene::new();
        scene.apply_all(demo::build(1280.0, 800.0, 0));
        install(&mut scene, 1280.0, 1);
        set_minimized(&mut scene, 1280.0, &[(7, "Notes".into()), (9, "Music".into())]);
        let notes = minimized_rect(&scene, 7).expect("an entry");
        let music = minimized_rect(&scene, 9).expect("an entry");
        assert!(notes.x + notes.w <= music.x, "in the order minimized");
        assert!(music.x + music.w <= 1280.0 - 400.0 - SHARING_W, "left of the indicator");
        let (cx, cy) = (notes.x + 5.0, notes.y + 5.0);
        assert_eq!(press(&scene, cx, cy), Some(Action::Restore(7)));
        set_minimized(&mut scene, 1280.0, &[(9, "Music".into())]);
        assert_eq!(minimized_rect(&scene, 7), None, "gone with its window");
        assert!(minimized_rect(&scene, 9).is_some());
    }

    #[test]
    fn the_sharing_indicator_shows_only_while_sharing_and_stops_it() {
        let mut scene = Scene::new();
        scene.apply_all(demo::build(1280.0, 800.0, 0));
        install(&mut scene, 1280.0, 1);
        let mid = 1280.0 - 400.0 - SHARING_W / 2.0;
        assert_eq!(press(&scene, mid, 15.0), None, "hidden while off");
        set_sharing(&mut scene, Some("● Sharing"));
        assert_eq!(scene.node(SHARING).unwrap().props["label"], "● Sharing");
        assert_eq!(press(&scene, mid, 15.0), Some(Action::StopSharing));
        set_sharing(&mut scene, None);
        assert_eq!(press(&scene, mid, 15.0), None);
    }
}
