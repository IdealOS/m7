// The player: a panel over the library while a video is open, which takes the
// window's input. Its first control is the seek slider, so it has the keyboard
// as the player opens: the arrows go back and on five seconds, Home and End to
// the ends. Space or K plays and pauses, J and L skip ten seconds (the dialog's
// actions, which keymap.json gives those keys), and Escape goes back to the
// library, closing the video.

import { button, dialog, each, group, hstack, label, progress, slider, surface, toolbar, vstack, type UiNode } from "@idealos/sdk";
import type { Player } from "./player.ts";
import { clock, fitted, PLAYER_ACTIONS, type Action } from "./videos.ts";

/** The toolbar's height, which the picture leaves room for. */
const BAR = 48;
/** Seconds a step of the slider (an arrow key) moves. */
const STEP = 5;

export function playerView(player: Player, title: () => string, size: () => { width: number; height: number }): UiNode {
  const act = (a: Action) => {
    if (a.kind === "toggle") player.toggle();
    else if (a.kind === "skip") player.skip(a.by);
    else player.seekTo(0);
  };
  const box = () => ({ w: Math.max(1, size().width), h: Math.max(1, size().height - BAR) });
  const shown = () => {
    const s = player.session();
    const b = box();
    return s ? fitted(b.w, b.h, s.width, s.height) : b;
  };
  return dialog(
    {
      hidden: () => player.doc() === null,
      w: () => size().width,
      h: () => size().height,
      padding: 0,
      gap: 0,
      class: "player",
      onCancel: () => player.close(),
      actions: () =>
        PLAYER_ACTIONS.map(({ id, label, does }) => ({ id, label, enabled: player.doc() !== null, run: () => act(does) })),
    },
    toolbar(
      { h: BAR, align: "center" },
      // First, so that it has the keyboard when the player opens.
      slider({
        value: () => player.position(),
        min: 0,
        max: () => Math.max(1, player.length()),
        step: STEP,
        grow: 1,
        min_w: 160,
        onChange: (secs) => player.seekTo(secs),
      }),
      label({
        text: () => `${clock(player.position())} / ${clock(player.length())}`,
        size: 13,
        color: "$muted",
        min_w: 96,
        align: "center",
      }),
      button({
        icon: () => (player.playing() ? "pause" : "play"),
        label: () => (player.playing() ? "Pause" : "Play"),
        onClick: () => player.toggle(),
        hidden: () => player.session() === null,
      }),
      label({ text: title, weight: "bold", truncate: true, max_w: 320 }),
      label({ text: () => player.notice(), color: "$muted", size: 12, truncate: true, max_w: 280, hidden: () => player.notice() === "" }),
      button({ icon: "x", label: "Close", onClick: () => player.close() }),
    ),
    vstack(
      { grow: 1, align: "center", justify: "center", class: "stage" },
      // A new surface node for each session, shaped like its picture, with
      // word over it while playing waits on the network. (Covered, the video
      // leaves its display plane and is drawn with the rest; it's still then.)
      each(
        () => {
          const s = player.session();
          return s ? [s.id] : [];
        },
        (id) => id,
        (id) =>
          group(
            { w: () => shown().w, h: () => shown().h },
            surface({ service: "video", id: id(), x: 0, y: 0, w: () => shown().w, h: () => shown().h, input: false }),
            // Faded as one, which draws it over the video: a window's plain
            // boxes go under its pictures.
            group(
              { x: 0, y: 0, w: () => shown().w, h: () => shown().h, opacity: 0.85, hidden: () => !player.buffering() },
              hstack(
                { x: 0, y: 0, w: () => shown().w, h: () => shown().h, align: "center", justify: "center" },
                vstack(
                  { class: "buffering", padding: 12, gap: 8, align: "center" },
                  label({ text: "Buffering…", color: "#ffffff", weight: "bold" }),
                  progress({ value: null, w: 120 }),
                ),
              ),
            ),
          ),
      ),
      label({
        text: () => player.problem() || (player.session() ? "" : "Opening…"),
        color: "#b0b0b0",
        hidden: () => player.session() !== null && player.problem() === "",
      }),
    ),
  );
}
