// The player: a panel over the library while a video is open, which takes the
// window's input. Its first control is the seek slider, so it has the keyboard
// as the player opens: the arrows go back and on five seconds, Home and End to
// the ends. Space or K plays and pauses, J and L skip ten seconds (the dialog's
// actions, which keymap.json gives those keys), and Escape goes back to the
// library, closing the video. F, a double click or the button has it fill the
// screen, the controls coming and going with the pointer; Escape then only leaves
// that (the compositor sees to it: the app doesn't hear that key).

import { button, dialog, each, group, hstack, label, progress, select, signal, slider, surface, toolbar, vstack, type UiNode } from "@idealos/sdk";
import { DETAILS_WIDTH, detailsButton, detailsPanel } from "./details.ts";
import { playsText } from "./facts.ts";
import { labelOf, NO_SUBTITLES, trackLabels, trackOf } from "./jellyfin.ts";
import type { Player } from "./player.ts";
import { clock, controlsShow, doubleClicks, fitted, PLAYER_ACTIONS, STEP, type Action } from "./videos.ts";

/** The toolbar's height, which the picture leaves room for. */
const BAR = 48;

/** How the player fills the screen: whether it does, and whether the pointer shows. */
export interface FullScreen {
  on: () => boolean;
  pointer: () => boolean;
  ask: (on: boolean) => void;
}

export function playerView(
  player: Player,
  title: () => string,
  size: () => { width: number; height: number },
  screen: FullScreen,
): UiNode {
  const full = screen.on;
  const turn = () => screen.ask(!full());
  const act = (a: Action) => {
    if (a.kind === "toggle") player.toggle();
    else if (a.kind === "full") turn();
    else if (a.kind === "skip") player.skip(a.by);
    else player.seekTo(0);
  };
  const [showDetails, setShowDetails] = signal(false);
  // The details go beside the picture: over it, they'd take it off its display plane.
  // On the whole screen there are none, and the controls go over the picture, which
  // stays as it is while they come and go.
  const top = () => (full() ? 0 : BAR);
  const box = () => ({
    w: Math.max(1, size().width - (showDetails() && !full() ? DETAILS_WIDTH : 0)),
    h: Math.max(1, size().height - top()),
  });
  const controls = () => controlsShow({ full: full(), pointer: screen.pointer(), playing: player.playing() });
  const shown = () => {
    const s = player.session();
    const b = box();
    return s ? fitted(b.w, b.h, s.width, s.height) : b;
  };
  const audio = () => player.tracks()?.audio ?? [];
  const subtitles = () => player.tracks()?.subtitles ?? [];
  const choose = (what: { audio?: number | null; subtitle?: number | null }) => {
    const t = player.tracks();
    if (t) player.choose({ ...t.playing, ...what });
  };
  return dialog(
    {
      hidden: () => player.doc() === null,
      w: () => size().width,
      h: () => size().height,
      padding: 0,
      gap: 0,
      class: () => (full() ? "player full" : "player"),
      onCancel: () => player.close(),
      actions: () =>
        PLAYER_ACTIONS.map(({ id, label, does }) => ({ id, label, enabled: player.doc() !== null, run: () => act(does) })),
    },
    group(
      { grow: 1 },
      hstack(
        { x: 0, y: top, w: () => size().width, h: () => box().h, gap: 0, align: "stretch" },
        vstack(
          { grow: 1, align: "center", justify: "center", class: "stage", onClick: doubleClicks(turn) },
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
        detailsPanel({
          of: () => player.doc(),
          shown: () => showDetails() && !full() && player.doc() !== null,
          plays: () => (player.session() ? playsText(player.served(), player.session()) : null),
        }),
      ),
      // A layer of its own over the picture, as the word on buffering is.
      group(
        { x: 0, y: 0, w: () => size().width, h: BAR, opacity: () => (full() ? 0.95 : 1), hidden: () => !controls() },
        toolbar(
          { x: 0, y: 0, w: () => size().width, h: BAR, align: "center" },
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
          // Only when there's a choice to make.
          select({
            options: () => trackLabels(audio()),
            value: () => labelOf(audio(), player.tracks()?.playing.audio ?? null),
            icon: "volume-2",
            max_w: 200,
            onChange: (l) => choose({ audio: trackOf(audio(), l) }),
            hidden: () => audio().length < 2,
          }),
          select({
            options: () => [NO_SUBTITLES, ...trackLabels(subtitles())],
            value: () => labelOf(subtitles(), player.tracks()?.playing.subtitle ?? null, NO_SUBTITLES),
            max_w: 200,
            onChange: (l) => choose({ subtitle: trackOf(subtitles(), l) }),
            hidden: () => subtitles().length === 0,
          }),
          label({ text: title, weight: "bold", truncate: true, max_w: 320 }),
          label({ text: () => player.notice(), color: "$muted", size: 12, truncate: true, max_w: 280, hidden: () => player.notice() === "" }),
          detailsButton(showDetails, () => setShowDetails(!showDetails()), full),
          button({
            icon: () => (full() ? "minimize" : "maximize"),
            label: () => (full() ? "Exit full screen" : "Full screen"),
            onClick: turn,
          }),
          button({ icon: "x", label: "Close", onClick: () => player.close() }),
        ),
      ),
    ),
  );
}
