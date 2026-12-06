// Videos: the videos importd has brought in, and a player for them.
//
// The window is the library: every `Video` from one live query, the latest
// imported first, each with its poster frame, title, length and size. Enter or a
// double-click on one, or Play, opens it in the player (player view.ts), a
// panel over the library: videod decodes it on the device's hardware and the
// compositor shows its frames in a surface. One video plays at a time; opening
// another, here or from Files, closes the one before. Escape goes back.

import style from "./style.css";
import {
  button,
  db,
  each,
  effect,
  hstack,
  image,
  label,
  memo,
  onCleanup,
  openWindow,
  opens,
  rect,
  signal,
  toolbar,
  virtualList,
  vstack,
} from "@idealos/sdk";
import { createPlayer } from "./player.ts";
import { clipOf, countText, details, FIELDS, newestFirst } from "./videos.ts";
import { playerView } from "./view.ts";

/** A row's poster, 16:9. */
const POSTER_W = 128;
const POSTER_H = 72;
const ROW = POSTER_H + 16;

const [size, setSize] = signal({ width: 1000, height: 680 });
const player = createPlayer();

const win = await openWindow({ title: "Videos", width: 1000, height: 680, style }, () => {
  const docs = db.live({ type: "Video", fields: FIELDS, limit: 10_000 });
  onCleanup(() => docs.close());
  const clips = memo(() => newestFirst(docs().map(clipOf)));
  const [selected, setSelected] = signal(0);
  const open = (row: number) => {
    const c = clips()[row];
    if (c) player.open(c.id);
  };
  const title = () => {
    const id = player.doc();
    return clips().find((c) => c.id === id)?.title ?? "Video";
  };
  return vstack(
    { grow: 1, gap: 0 },
    toolbar(
      { align: "center" },
      label({ text: () => (docs.ready() ? countText(clips().length) : "Loading…"), color: "$muted", grow: 1 }),
      button({ icon: "play", label: "Play", onClick: () => open(selected()), hidden: () => clips().length === 0 }),
    ),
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
    virtualList(
      {
        count: () => clips().length,
        rowHeight: ROW,
        grow: 1,
        hidden: () => clips().length === 0,
        selectable: "single",
        selected: () => [selected()],
        onSelectionChange: (rows) => setSelected(rows[0] ?? 0),
        onActivate: open,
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
    playerView(player, title, size),
  );
});

effect(() => setSize(win.size()));

// A video opened from Files (or osctl) plays here, closing the one before.
const stop = opens.onOpen(
  (doc, type) => {
    if (type === "Video") player.open(doc);
  },
  (error) => {
    if (error) console.error("Videos stopped hearing of videos:", error.message);
  },
);

await win.closed;
player.close();
stop();
