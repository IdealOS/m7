// The Jellyfin side of Videos: signing in, a library's posters, a series'
// seasons and episodes, and an item's details. Everything shown comes from the
// documents jellyfind keeps; the app asks jellyfind only to sign in or out
// and to sync now.

import {
  button,
  dialog,
  each,
  hstack,
  icon,
  image,
  label,
  memo,
  rect,
  request,
  signal,
  textField,
  virtualList,
  vstack,
  type UiNode,
} from "@idealos/sdk";
import { detailsButton, detailsPanel } from "./details.ts";
import {
  columnsFor,
  episodeTitle,
  loginProblem,
  progressOf,
  seasons,
  SERVICE,
  subtitle,
  type Item,
} from "./jellyfin.ts";
import { clock } from "./videos.ts";

/** A poster tile, 2:3, and the room under it for its name. */
export const TILE_W = 150;
export const TILE_H = 225;
const CAPTION = 52;
const GAP = 18;
const PADDING = 24;
/** An episode's picture, 16:9, and its row. */
const THUMB_W = 160;
const THUMB_H = 90;
const EPISODE_ROW = THUMB_H + 20;

/** Signing in: the server's address, a user and a password, which goes
 * straight to jellyfind and isn't kept here. */
export function signInPanel(props: { hidden: () => boolean }): UiNode {
  const [address, setAddress] = signal("");
  const [user, setUser] = signal("");
  const [password, setPassword] = signal("");
  const [problem, setProblem] = signal("");
  const [busy, setBusy] = signal(false);
  const signIn = async () => {
    if (busy()) return;
    if (!address().trim() || !user().trim()) {
      setProblem("Type the server's address and your user name.");
      return;
    }
    setBusy(true);
    setProblem("");
    try {
      await request(SERVICE, "login", { address: address(), user: user(), password: password() }, { timeoutMs: 60_000 });
      setPassword("");
    } catch (e) {
      setProblem(loginProblem(e));
    } finally {
      setBusy(false);
    }
  };
  return vstack(
    { grow: 1, align: "center", justify: "center", hidden: props.hidden },
    vstack(
      { gap: 12, w: 380 },
      icon({ name: "tv", size: 40, color: "$muted" }),
      label({ text: "Sign in to Jellyfin", size: 20, weight: "bold" }),
      label({
        text: "Watch the films and shows on your Jellyfin server. Your password goes to the server once; only the sign-in it gives back is kept, safely.",
        color: "$muted",
        size: 13,
      }),
      textField({ placeholder: "Server address, like 192.168.1.20:8096", value: address, onChange: setAddress, onSubmit: () => void signIn() }),
      textField({ placeholder: "User name", value: user, onChange: setUser, onSubmit: () => void signIn() }),
      textField({ placeholder: "Password", secret: true, value: password, onChange: setPassword, onSubmit: () => void signIn() }),
      label({ text: problem, color: "$danger", size: 13, hidden: () => !problem() }),
      hstack(
        { justify: "end" },
        button({ icon: "log-in", label: () => (busy() ? "Signing in…" : "Sign in"), class: "primary", onClick: () => void signIn() }),
      ),
    ),
  );
}

/** A thin bar showing how far through something the user is. It keeps its
 * room when there's nothing to show, so tiles in a row line up. */
function progressBar(p: () => number | null, w: number): UiNode {
  return hstack(
    { w, h: 4, gap: 0 },
    rect({ w: () => Math.max(1, Math.round(w * (p() ?? 0))), h: 4, color: () => (p() === null ? "transparent" : "$accent"), radius: 2 }),
    rect({ grow: 1, h: 4, color: () => (p() === null ? "transparent" : "#80808040"), radius: 2 }),
  );
}

/** An item's picture, `w` x `h`, or a plain box with its name if it has none. */
function picture(item: () => Item | undefined, w: number, h: number, onClick: () => void): UiNode {
  return vstack(
    { gap: 0, w, h },
    each(
      () => {
        const p = item()?.poster;
        return p ? [p] : [];
      },
      (hash) => hash,
      (hash) => image({ blob: hash(), w, h, fit: "cover", radius: 6, onClick }),
      { w, h, hidden: () => item()?.poster === undefined },
    ),
    button({
      label: () => item()?.name ?? "",
      w,
      h,
      class: "noposter",
      onClick,
      hidden: () => item() === undefined || item()?.poster !== undefined,
    }),
  );
}

/** A grid of posters, as many across as fit in `width`, each opening with `open`. */
export function posterGrid(props: {
  items: () => Item[];
  width: () => number;
  open: (item: Item) => void;
  /** An item's name, and the line under it. */
  words: (item: Item) => { name: string; under: string };
  empty: () => string;
  hidden: () => boolean;
}): UiNode {
  const cols = memo(() => columnsFor(props.width(), TILE_W, GAP, PADDING));
  const rows = () => Math.ceil(props.items().length / cols());
  return vstack(
    { grow: 1, gap: 0, hidden: props.hidden },
    vstack({ padding: 40, hidden: () => props.items().length > 0 }, label({ text: props.empty, color: "$muted", align: "center" })),
    virtualList(
      { count: rows, rowHeight: TILE_H + CAPTION + GAP, grow: 1, scrollKeys: true, hidden: () => props.items().length === 0 },
      (r) =>
        each(
          () => [cols()],
          String,
          (n) =>
            hstack(
              { gap: GAP, padding: [GAP / 2, PADDING, GAP / 2, PADDING], align: "start" },
              ...Array.from({ length: n() }, (_, c) => {
                const item = () => props.items()[r * n() + c];
                const open = () => {
                  const it = item();
                  if (it) props.open(it);
                };
                return vstack(
                  { gap: 6, w: TILE_W, hidden: () => item() === undefined },
                  picture(item, TILE_W, TILE_H, open),
                  progressBar(() => (item() ? progressOf(item()!) : null), TILE_W),
                  // The name opens it too (and takes the keyboard, as the picture can't).
                  button({ label: () => (item() ? props.words(item()!).name : ""), class: "caption", w: TILE_W, onClick: open }),
                  label({ text: () => (item() ? props.words(item()!).under : ""), color: "$muted", size: 12, truncate: true, align: "center" }),
                );
              }),
            ),
        ),
    ),
  );
}

/** A row of the series page: a season's heading, or an episode. */
type Row = { heading: string } | { episode: Item };

/** A series: its poster and overview, then its seasons' episodes. Enter or a
 * double-click on an episode opens it. */
export function seriesPage(props: {
  items: () => Item[];
  series: () => Item | null;
  open: (item: Item) => void;
  back: () => void;
}): UiNode {
  const rows = memo((): Row[] => {
    const s = props.series();
    if (!s) return [];
    const out: Row[] = [];
    for (const { season, episodes } of seasons(props.items(), s.jid)) {
      out.push({ heading: season ? season.name : "Other episodes" });
      for (const e of episodes) out.push({ episode: e });
    }
    return out;
  });
  const [selected, setSelected] = signal(1);
  const episodeAt = (i: number) => {
    const r = rows()[i];
    return r && "episode" in r ? r.episode : undefined;
  };
  return vstack(
    { grow: 1, gap: 0, hidden: () => props.series() === null },
    hstack(
      { gap: 20, padding: [16, 24], align: "start" },
      picture(() => props.series() ?? undefined, 120, 180, () => {}),
      vstack(
        { gap: 6, grow: 1 },
        hstack(
          { gap: 8, align: "center" },
          button({ icon: "arrow-left", label: "Back", onClick: props.back }),
        ),
        label({ text: () => props.series()?.name ?? "", size: 22, weight: "bold" }),
        label({ text: () => (props.series() ? subtitle(props.series()!) : ""), color: "$muted", size: 13 }),
        label({ text: () => props.series()?.overview ?? "", size: 13, hidden: () => !props.series()?.overview }),
      ),
    ),
    virtualList(
      {
        count: () => rows().length,
        rowHeight: EPISODE_ROW,
        grow: 1,
        selectable: "single",
        selected: () => [selected()],
        onSelectionChange: (r) => setSelected(r[0] ?? 0),
        onActivate: (i) => {
          const e = episodeAt(i);
          if (e) props.open(e);
        },
      },
      (i) => {
        const row = () => rows()[i];
        const heading = () => {
          const r = row();
          return r && "heading" in r ? r.heading : "";
        };
        const ep = () => episodeAt(i);
        return vstack(
          { gap: 0 },
          vstack({ padding: [EPISODE_ROW - 36, 24, 0, 24], hidden: () => heading() === "" }, label({ text: heading, size: 16, weight: "bold" })),
          hstack(
            { gap: 16, padding: [10, 24], align: "center", hidden: () => ep() === undefined },
            vstack({ gap: 4 }, picture(ep, THUMB_W, THUMB_H, () => ep() && props.open(ep()!)), progressBar(() => (ep() ? progressOf(ep()!) : null), THUMB_W)),
            vstack(
              { gap: 4, grow: 1 },
              label({ text: () => (ep() ? episodeTitle(ep()!) : ""), weight: "bold", truncate: true }),
              label({ text: () => (ep() ? subtitle(ep()!) : ""), color: "$muted", size: 12 }),
              label({ text: () => ep()?.overview ?? "", size: 12, color: "$muted", truncate: true }),
            ),
            icon({ name: "check", color: "$muted", hidden: () => !ep()?.played }),
          ),
        );
      },
    ),
  );
}

/** A film's, episode's or video's details, over the library. */
export function detailsDialog(props: {
  item: () => Item | null;
  close: () => void;
  /** Play it, from where it was stopped if `resume`. */
  play: (it: Item, resume: boolean) => void;
}): UiNode {
  const it = () => props.item() ?? undefined;
  const [showDetails, setShowDetails] = signal(false);
  const resumable = () => it()?.position !== undefined && it()?.played !== true;
  const play = (resume: boolean) => {
    const i = props.item();
    if (i) props.play(i, resume);
  };
  return dialog(
    { hidden: () => props.item() === null, onCancel: props.close, gap: 16, padding: 24, w: 640 },
    hstack(
      { gap: 20, align: "start" },
      vstack(
        { gap: 0 },
        vstack({ hidden: () => it()?.kind === "episode" }, picture(it, 160, 240, () => {})),
        vstack({ hidden: () => it()?.kind !== "episode" }, picture(it, 240, 135, () => {})),
      ),
      vstack(
        { gap: 8, grow: 1 },
        label({ text: () => it()?.seriesName ?? "", color: "$muted", size: 13, hidden: () => !it()?.seriesName }),
        label({ text: () => it()?.name ?? "", size: 20, weight: "bold" }),
        label({ text: () => (it() ? subtitle(it()!) : ""), color: "$muted", size: 13 }),
        progressBar(() => (it() ? progressOf(it()!) : null), 200),
        label({
          text: () => (it()?.position !== undefined ? `Stopped at ${clock(it()!.position!)}` : ""),
          color: "$muted",
          size: 12,
          hidden: () => it()?.position === undefined || it()?.played === true,
        }),
        label({ text: () => it()?.overview ?? "", size: 13, hidden: () => !it()?.overview }),
      ),
    ),
    detailsPanel({
      of: () => (it() ? `jellyfin:${it()!.jid}` : null),
      shown: () => showDetails() && it() !== undefined,
      across: { w: 592, h: 270 },
    }),
    hstack(
      { justify: "end", gap: 8 },
      detailsButton(showDetails, () => setShowDetails(!showDetails())),
      button({ label: "Close", onClick: props.close }),
      button({ icon: "rotate-ccw", label: "From the start", onClick: () => play(false), hidden: () => !resumable() }),
      button({
        icon: "play",
        label: () => (resumable() ? `Resume from ${clock(it()!.position!)}` : "Play"),
        class: "primary",
        onClick: () => play(resumable()),
      }),
    ),
  );
}
