// Video Editor: trims a video and cuts parts out of it, for screen recordings above all.
//
// On the left the videos on this device, the latest first; the one chosen has its
// picture, a timeline of its pieces (pieces.ts) and what can be done (editor.ts). The
// Video is never changed: the edit is a document of its own (store.ts), and saving makes
// a new Video (save.ts). videod plays it and cuts it, copying what's kept as it's coded.
// A cut between the video's keyframes needs a device that can code video; elsewhere cuts
// fall on them: each second, in a screen recording.

import style from "./style.css";
import { type AppAction, type AppWindow, db, each, hstack, image, label, listStatus, memo, onCleanup, opens, openWindow, rect, signal, split, video, virtualList, vstack, windowsKept } from "moxonkit";
import { type Clip, clipOf, details, FIELDS, newestFirst } from "../../videos/src/videos.ts";
import { type Editor, editor } from "./editor.ts";
import type { Film } from "./pieces.ts";
import { type Store, store } from "./store.ts";

const WIDTH = 1180;
const HEIGHT = 760;
/** The list's share of the window, and its rows. */
const LIST = 0.2;
const ROW = 60;
const POSTER = { w: 72, h: 44 };

const [openId, setOpenId] = signal<string | null>(null);
const [win, setWin] = signal<AppWindow | null>(null);
const [now, setNow] = signal<Editor | null>(null);

const kept = (await windowsKept())[0];
if (typeof kept === "string") setOpenId(kept);

/** Why a video can't be edited, in words. */
function why(e: unknown): string {
  const code = (e as { code?: unknown } | null)?.code;
  if (code === "not_cuttable") return "This video can't be edited: only H.264 video in an MP4 file can be.";
  return `This video couldn't be opened: ${e instanceof Error ? e.message : String(e)}`;
}

const main = await openWindow(
  {
    title: "Video Editor",
    width: WIDTH,
    height: HEIGHT,
    style,
    keep: () => openId() ?? undefined,
    menu: [{ action: "videos-editor.save" }],
    actions: (): AppAction[] => now()?.actions() ?? [],
  },
  () => {
    const docs = db.live({ type: "Video", fields: FIELDS, limit: 10_000 });
    onCleanup(() => docs.close());
    const clips = memo(() => newestFirst(docs().map(clipOf)));
    const current = memo(() => clips().find((c) => c.id === openId()));

    const row = (i: number) => {
      const c = () => clips()[i];
      const thumb = { w: POSTER.w, h: POSTER.h };
      return hstack(
        { gap: 10, padding: [8, 12], align: "center", hidden: () => c() === undefined },
        each(
          () => (c()?.poster ? [c()!.poster!] : []),
          (hash) => hash,
          (hash) => image({ blob: hash(), ...thumb, fit: "cover", radius: 4 }),
          { ...thumb, hidden: () => c()?.poster === undefined },
        ),
        rect({ ...thumb, min_w: thumb.w, radius: 4, color: "#202020", hidden: () => c()?.poster !== undefined }),
        vstack(
          { gap: 2, grow: 1 },
          label({ text: () => c()?.title ?? "", truncate: true }),
          label({ text: () => (c() ? details(c() as Clip) : ""), size: 12, color: "$muted", truncate: true }),
        ),
      );
    };
    const list = vstack(
      { grow: 1, class: "side" },
      hstack({ padding: [10, 12] }, label({ text: "Videos", weight: "bold" })),
      listStatus({ loading: docs.loading, empty: () => (docs.ready() && clips().length === 0 ? "No videos yet." : ""), padding: [4, 12] }),
      virtualList(
        {
          count: () => clips().length,
          rowHeight: ROW,
          grow: 1,
          selectable: "single",
          selected: () => {
            const i = clips().findIndex((c) => c.id === openId());
            return i >= 0 ? [i] : [];
          },
          onSelectionChange: (rows) => {
            const c = clips()[rows[0] ?? -1];
            if (c) setOpenId(c.id);
          },
        },
        row,
      ),
    );

    const size = () => {
      const s = win()?.size() ?? { width: WIDTH, height: HEIGHT };
      return { w: s.width * (1 - LIST), h: s.height };
    };
    /** The video `id`, once what it's like and how it was left are here. */
    const one = (id: string) => {
      const [ready, setReady] = signal<{ film: Film; store: Store } | null>(null);
      const [problem, setProblem] = signal("");
      let gone = false;
      onCleanup(() => {
        gone = true;
      });
      void (async () => {
        const p = await video.cutPoints(id);
        const film: Film = { frameRate: p.frame_rate, frames: p.frames, points: p.points, exact: p.exact };
        const s = await store(id, film, (e) => console.error("Video Editor couldn't keep the edit:", e.message));
        if (!gone) setReady({ film, store: s });
      })().catch((e: unknown) => setProblem(why(e)));
      return vstack(
        { grow: 1, h: "fill" },
        each(
          () => (ready() ? [ready()!] : []),
          () => id,
          (r) => {
            const clip = () => clips().find((c) => c.id === id);
            const e = editor({ doc: id, ...r(), title: () => clip()?.title ?? "", poster: () => clip()?.poster, size, window: win });
            setNow(e);
            onCleanup(() => setNow((was) => (was === e ? null : was)));
            return e.node;
          },
          { grow: 1, hidden: () => ready() === null },
        ),
        vstack(
          { grow: 1, align: "center", justify: "center", padding: 40, hidden: () => ready() !== null },
          label({ text: () => problem() || "Opening…", color: "$muted", align: "center" }),
        ),
      );
    };
    const right = vstack(
      { grow: 1 },
      each(() => (current() ? [current()!.id] : []), (id) => id, (id) => one(id()), { grow: 1, hidden: () => current() === undefined }),
      vstack(
        { grow: 1, align: "center", justify: "center", hidden: () => current() !== undefined },
        label({ text: () => (docs.ready() ? "Choose a video to trim it, or cut parts out." : ""), color: "$muted" }),
      ),
    );
    return split({ ratio: LIST, grow: 1 }, list, right);
  },
);
setWin(main);

const stop = opens.onOpen((doc, type) => {
  if (type !== "Video") return;
  setOpenId(doc);
  void main.raise();
});
// Still listening, it would go on with no window, and show what it was sent nowhere.
void main.closed.then(stop);
