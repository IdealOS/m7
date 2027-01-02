// Videos: the videos on this device, and a Jellyfin server's films and shows.
//
// The sidebar picks which. "Videos" is every `Video` importd has brought in,
// from one live query, the latest imported first, each with its poster frame,
// title, length and size. Enter or a double-click on one, or Play, opens it in
// the player (player view.ts), a panel over the library: videod decodes it on
// the device's hardware and the compositor shows its frames in a surface. One
// video plays at a time; opening another, here or from Files, closes the one
// before. Escape goes back. The selected ones can be deleted (the SDK's `deleting`).
//
// Under it, once signed in to a Jellyfin server (library.ts), are the
// server's libraries as posters, which jellyfind keeps as documents; a series
// opens to its seasons and episodes, and a film or episode to its details.
// Signed out, a row there signs in.

import style from "./style.css";
import {
  button,
  checkbox,
  db,
  each,
  effect,
  deleting,
  eraseChoice,
  hstack,
  image,
  label,
  memo,
  onCleanup,
  openWindow,
  opens,
  rect,
  request,
  select,
  signal,
  split,
  stored,
  stream,
  toolbar,
  virtualList,
  vstack,
  type AppAction,
  type Progress,
} from "moxonkit";
import {
  ARRANGEMENT_KEY,
  arrangementFrom,
  continuing,
  ITEM,
  itemOf,
  libraries,
  mixedTitle,
  nextUp,
  SERVER,
  serverOf,
  SERVICE,
  shelf,
  sidebarRows,
  SORTS,
  subtitle,
  syncText,
  type Item,
  type Place,
} from "./jellyfin.ts";
import { detailsButton, detailsPanel } from "./details.ts";
import { detailsDialog, posterGrid, seriesPage, signInPanel } from "./library.ts";
import { createPlayer } from "./player.ts";
import { sidebar } from "./sidebar.ts";
import { afterDeleting, clipOf, details, FIELDS, newestFirst, videoCount } from "./videos.ts";
import { playerView } from "./view.ts";

/** A row's poster, 16:9. */
const POSTER_W = 128;
const POSTER_H = 72;
const ROW = POSTER_H + 16;

/** The context menu of this device's videos. */
const PLAY = "Play";
const EDIT = "Edit";

const [size, setSize] = signal({ width: 1100, height: 720 });
const [ratio, setRatio] = signal(0.2);
const player = createPlayer();
const [full, setFull] = signal(false);
const [pointer, setPointer] = signal(true);

// Given by the window's build, which knows what's selected.
let actions = (): AppAction[] => [];

const options = {
  title: "Videos",
  width: 1100,
  height: 720,
  style,
  onFullScreen: (on: boolean) => {
    setFull(on);
    setPointer(true);
  },
  onPointer: setPointer,
  actions: () => actions(),
};
const win = await openWindow(options, () => {
  const docs = db.live({ type: "Video", fields: FIELDS, limit: 10_000 });
  const serverDocs = db.live({ type: SERVER, limit: 1 });
  const itemDocs = db.live({ type: ITEM, limit: 10_000 });
  onCleanup(() => {
    docs.close();
    serverDocs.close();
    itemDocs.close();
  });
  const clips = memo(() => newestFirst(docs().map(clipOf)));
  // How a sync is going, from jellyfind as it happens (it isn't kept in the document).
  type JellyfinStatus = { progress?: Progress | null };
  const [syncing, setSyncing] = signal<JellyfinStatus | null>(null);
  onCleanup(stream<JellyfinStatus>(SERVICE, "watch", null, setSyncing, () => setSyncing(null)));
  const server = memo(() => {
    const s = serverOf(serverDocs()[0]);
    const p = syncing()?.progress;
    return s && p ? { ...s, progress: p } : s;
  });
  const items = memo(() => itemDocs().map(itemOf).filter((i): i is Item => i !== null));
  const libs = memo(() => libraries(items()));
  const started = memo(() => continuing(items()));
  const next = memo(() => nextUp(items()));
  const rows = memo(() => sidebarRows(server(), libs(), started().length, next().length));
  const arrangement = stored(ARRANGEMENT_KEY, arrangementFrom);

  // Where the window is: what the user chose, or until they choose, Jellyfin
  // when signed in (it's what Videos is mostly for), else this device's videos.
  const [chosen, setChosen] = signal<Place | null>(null);
  const place = (): Place => {
    const c = chosen();
    const s = server();
    if (c && (c.kind === "device" || (c.kind === "signin" && !s))) return c;
    if (c && s) {
      if (c.kind === "continue" && started().length > 0) return c;
      if (c.kind === "next" && next().length > 0) return c;
      if (c.kind === "library" && libs().some((l) => l.jid === c.jid)) return c;
    }
    if (s) {
      if (started().length > 0) return { kind: "continue" };
      if (next().length > 0) return { kind: "next" };
      const first = libs()[0];
      if (first) return { kind: "library", jid: first.jid };
      return { kind: "continue" };
    }
    return clips().length > 0 || !docs.ready() ? { kind: "device" } : { kind: "signin" };
  };
  const [series, setSeries] = signal<string | null>(null);
  const [opened, setOpened] = signal<Item | null>(null);
  const choose = (p: Place) => {
    setChosen(p);
    setSeries(null);
  };
  const seriesItem = () => {
    const jid = series();
    return jid ? (items().find((i) => i.jid === jid && i.kind === "series") ?? null) : null;
  };
  const openItem = (it: Item) => {
    if (it.kind === "series") setSeries(it.jid);
    else setOpened(it);
  };
  const onJellyfin = () => place().kind !== "device" && place().kind !== "signin";
  const shown = memo(() => {
    const p = place();
    if (p.kind === "continue") return started();
    if (p.kind === "next") return next();
    if (p.kind === "library") return shelf(items(), p.jid, arrangement.value());
    return [];
  });
  const title = () => {
    const p = place();
    if (p.kind === "continue") return "Continue watching";
    if (p.kind === "next") return "Next up";
    if (p.kind === "library") return libs().find((l) => l.jid === p.jid)?.name ?? "";
    return "";
  };
  // The order and filter are for a library's posters, not a series' page.
  const arranging = () => place().kind === "library" && series() === null;
  const [now, setNow] = signal(Date.now());
  const tick = setInterval(() => setNow(Date.now()), 30_000);
  onCleanup(() => clearInterval(tick));
  const signOut = async () => {
    setSeries(null);
    setOpened(null);
    setChosen(null);
    try {
      await request(SERVICE, "logout", null, { timeoutMs: 60_000 });
    } catch (e) {
      console.error("Videos couldn't sign out of Jellyfin:", e instanceof Error ? e.message : String(e));
    }
  };

  // Kept by id, not row: a recording that arrives moves the rows down, and Delete
  // must still take the one that was selected. Until one is, it's the first.
  const [picked, setPicked] = signal<readonly string[]>([]);
  const selected = memo((): number[] => {
    const ids = picked();
    const rows = clips().flatMap((c, i) => (ids.includes(c.id) ? [i] : []));
    return rows.length > 0 || clips().length === 0 ? rows : [0];
  });
  const picks = () => selected().map((i) => clips()[i]);
  const bin = deleting({
    type: "Video",
    one: "video",
    many: "videos",
    gone: (ids) => {
      if (!ids.some((id) => picked().includes(id)) && picked().length > 0) return;
      const next = afterDeleting(clips(), ids);
      setPicked(next === undefined ? [] : [next]);
    },
    back: setPicked,
  });
  const onDevice = () => place().kind === "device" && clips().length > 0;
  actions = () => [
    { id: "videos.delete", label: "Delete", enabled: onDevice(), run: () => bin.remove(picks()) },
    { id: "undo", enabled: place().kind === "device" && bin.canUndo(), run: bin.undo },
  ];
  const open = (row: number) => {
    const c = clips()[row];
    if (c) player.open(c.id);
  };
  /** Trim it, or cut parts out, in the Video Editor. */
  const edit = (row: number) => {
    const c = clips()[row];
    if (!c) return;
    opens.open(c.id, undefined, "org.moxon-os.videos-editor").catch((e: Error) => console.error("Videos couldn't open the Video Editor:", e.message));
  };
  const [showDetails, setShowDetails] = signal(false);
  const playerTitle = () => {
    if (player.title()) return player.title();
    const id = player.doc();
    return clips().find((c) => c.id === id)?.title ?? "Video";
  };

  // This device's videos.
  const device = vstack(
    { grow: 1, gap: 0, hidden: () => place().kind !== "device" },
    toolbar(
      { align: "center" },
      label({ text: () => (docs.ready() ? videoCount(clips().length) : "Loading…"), color: "$muted", grow: 1 }),
      button({ icon: "play", label: "Play", onClick: () => open(selected()[0]), hidden: () => clips().length === 0 }),
      button({ icon: "scissors", label: "Edit", onClick: () => edit(selected()[0]), hidden: () => clips().length === 0 }),
      button({ icon: "trash-2", label: "Delete", onClick: () => bin.remove(picks()), hidden: () => clips().length === 0 }),
      detailsButton(showDetails, () => setShowDetails(!showDetails()), () => clips().length === 0),
    ),
    bin.notice(),
    vstack(
      { padding: 40, hidden: () => !docs.ready() || clips().length > 0 },
      label({
        text: () =>
          docs.error()
            ? `Couldn't read the videos: ${docs.error()!.message}`
            : "No videos yet. Import some with Files (MP4, MOV or MKV): they'll show here.",
        color: "$muted",
        align: "center",
      }),
    ),
    hstack(
      { grow: 1, gap: 0, align: "stretch", hidden: () => clips().length === 0 },
      virtualList(
        {
          count: () => clips().length,
          rowHeight: ROW,
          grow: 1,
          selectable: "multiple",
          selected,
          onSelectionChange: (rows) => setPicked(rows.flatMap((i) => clips()[i]?.id ?? [])),
          onActivate: open,
          contextMenu: () => [PLAY, EDIT, { action: "videos.delete" }, eraseChoice(bin.synced())],
          onContextMenu: (o) => {
            if (o === PLAY) open(selected()[0]);
            else if (o === EDIT) edit(selected()[0]);
            else if (o === eraseChoice(bin.synced())) bin.ask(picks());
          },
        },
        (row) => {
          const clip = () => clips()[row];
          return hstack(
            { gap: 14, padding: [8, 16], align: "center" },
            // A clip without a poster (none could be decoded) shows a dark frame.
            each(
              () => {
                const poster = clip()?.poster;
                return poster ? [poster] : [];
              },
              (hash) => hash,
              (hash) => image({ blob: hash(), w: POSTER_W, h: POSTER_H, fit: "cover", radius: 4 }),
              { w: POSTER_W, h: POSTER_H, hidden: () => clip()?.poster === undefined },
            ),
            rect({ w: POSTER_W, h: POSTER_H, radius: 4, color: "#202020", hidden: () => clip()?.poster !== undefined }),
            vstack(
              { gap: 4, grow: 1 },
              label({ text: () => clip()?.title ?? "", weight: "bold", truncate: true }),
              label({ text: () => (clip() ? details(clip()!) : ""), color: "$muted", size: 13 }),
            ),
          );
        },
      ),
      detailsPanel({ of: () => clips()[selected()[0]]?.id ?? null, shown: () => showDetails() && place().kind === "device" }),
    ),
  );

  // The Jellyfin server's library.
  const jellyfin = vstack(
    { grow: 1, gap: 0, hidden: () => !onJellyfin() },
    toolbar(
      { align: "center" },
      label({ text: title, weight: "bold", truncate: true, max_w: 320 }),
      label({
        text: () => (server() ? syncText(server()!, now()) : ""),
        color: () => (server()?.error && !server()?.syncing ? "$danger" : "$muted"),
        size: 13,
        truncate: true,
        grow: 1,
      }),
      select({
        options: SORTS.map((s) => s.label),
        value: () => SORTS.find((s) => s.sort === arrangement.value().sort)!.label,
        onChange: (l) => arrangement.save({ ...arrangement.value(), sort: SORTS.find((s) => s.label === l)?.sort ?? "name" }),
        hidden: () => !arranging(),
      }),
      checkbox({
        label: "Unwatched only",
        checked: () => arrangement.value().unwatched,
        onChange: (unwatched) => arrangement.save({ ...arrangement.value(), unwatched }),
        hidden: () => !arranging(),
      }),
      button({ icon: "refresh-cw", label: "Sync", onClick: () => void request(SERVICE, "sync").catch(() => {}) }),
      button({ icon: "log-out", label: "Sign out", onClick: () => void signOut() }),
    ),
    posterGrid({
      items: shown,
      width: () => size().width * (1 - ratio()),
      open: openItem,
      words: (it) => (place().kind === "library" ? { name: it.name, under: subtitle(it) } : mixedTitle(it)),
      empty: () =>
        server()?.syncing
          ? "Fetching the library from the server…"
          : place().kind === "continue"
            ? "Nothing started yet."
            : arrangement.value().unwatched
              ? "Nothing left to watch in this library."
              : "Nothing in this library.",
      hidden: () => series() !== null,
    }),
    seriesPage({ items, series: seriesItem, open: openItem, back: () => setSeries(null) }),
  );

  return vstack(
    { grow: 1, gap: 0 },
    split(
      { ratio, onChange: setRatio, grow: 1 },
      sidebar({ rows, chosen: place, choose }),
      vstack({ grow: 1, gap: 0 }, device, jellyfin, signInPanel({ hidden: () => place().kind !== "signin" })),
    ),
    detailsDialog({
      item: opened,
      close: () => setOpened(null),
      play: (it, resume) => {
        setOpened(null);
        const name = it.seriesName ? `${it.seriesName}: ${it.name}` : it.name;
        player.openItem(it.jid, name, resume ? (it.position ?? 0) : 0);
      },
    }),
    bin.dialog(),
    playerView(player, playerTitle, size, { on: full, pointer, ask: (on) => void win.setFullScreen(on).catch(() => {}) }),
  );
});

effect(() => setSize(win.size()));
// The library doesn't fill the screen: only a video does.
effect(() => {
  if (full() && player.doc() === null) void win.setFullScreen(false).catch(() => {});
});

// A video opened from Files (or osctl) plays here, closing the one before.
const stop = opens.onOpen(
  (doc, type) => {
    if (type !== "Video") return;
    player.open(doc);
    // It may be behind Files.
    void win.raise();
  },
  (error) => {
    if (error) console.error("Videos stopped hearing of videos:", error.message);
  },
);

await win.closed;
player.close();
stop();
