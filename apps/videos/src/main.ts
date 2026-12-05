// Videos: plays a Video, opened with `osctl open DOC` (or from Files, once it
// knows videos). session grants it read access to that one video; videod decodes
// it on the device's hardware and the compositor shows the frames in a surface.
// A first cut for #228: one window a video, Play/Pause and Restart. The library,
// containers and sound come with #230.

import { button, hstack, label, openWindow, opens, signal, surface, video, vstack } from "@idealos/sdk";

/** The picture's width in the window, in logical pixels. */
const WIDTH = 960;

/** Windows open: with none left, stop listening, so the app ends. */
let windows = 0;

const stop = opens.onOpen(
  (doc, type) => {
    if (type === "Video") void play(doc);
  },
  (error) => {
    if (error) console.error("Videos stopped hearing of videos:", error.message);
  },
);

async function play(doc: string): Promise<void> {
  let v: video.VideoSession;
  try {
    v = await video.open(doc, { onEnded: () => setPlaying(false) });
  } catch (e) {
    console.error("Videos couldn't open a video:", e instanceof Error ? e.message : e);
    return;
  }
  const [playing, setPlaying] = signal(false);
  const height = Math.round((WIDTH * v.height) / v.width);
  const seconds = (v.frames / v.frameRate).toFixed(1);
  windows++;
  const win = await openWindow({ title: "Videos", width: WIDTH, height: height + 56 }, () =>
    vstack(
      { grow: 1 },
      surface({ service: "video", id: v.id, w: WIDTH, h: height, input: false }),
      hstack(
        { padding: 10, gap: 10, align: "center" },
        button({
          label: () => (playing() ? "Pause" : "Play"),
          onClick: () => {
            const next = !playing();
            setPlaying(next);
            void (next ? v.play() : v.pause());
          },
        }),
        button({ label: "Restart", onClick: () => void v.seek(0) }),
        label({ text: `${v.width}×${v.height}, ${v.frameRate} fps, ${seconds} s`, color: "$muted" }),
      ),
    ),
  );
  void v.closed.then((why) => {
    if (why) console.error("Videos: the video stopped:", why);
    win.close();
  });
  await win.closed;
  v.close();
  if (--windows === 0) stop();
}
