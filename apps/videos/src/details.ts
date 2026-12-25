// A video's Details: what its file is (resolution, codec, bitrate, tracks), and
// while it plays, how it gets here. videod says for a video on this device, the
// jellyfin service for one on the server; asked only while they're shown.

import { button, each, effect, hstack, label, request, scroll, signal, video, vstack, type UiNode, type VideoInfo } from "@idealos/sdk";
import { factsOf, type Fact } from "./facts.ts";
import { SERVICE } from "./jellyfin.ts";

/** How wide they are beside a picture or a list. */
export const DETAILS_WIDTH = 280;
/** How wide the names are, beside their values. */
const NAME_WIDTH = 100;

/** What's asked about: a Video's id, or `jellyfin:` and an item's id. */
async function describe(id: string): Promise<VideoInfo> {
  if (!id.startsWith("jellyfin:")) return video.describe(id);
  return request<VideoInfo>(SERVICE, "describe", { item: id.slice("jellyfin:".length) }, { timeoutMs: 60_000 });
}

export interface DetailsProps {
  /** The video, as [`Player.doc`] has it; null for none. */
  of: () => string | null;
  shown: () => boolean;
  /** While it plays, how. */
  plays?: () => string | null;
  /** In a dialog, this wide and high: each name beside its value. */
  across?: { w: number; h: number };
}

export function detailsPanel(p: DetailsProps): UiNode {
  const [got, setGot] = signal<{ of: string; info?: VideoInfo; problem?: string } | null>(null);
  const wanted = () => (p.shown() ? p.of() : null);
  let asked: string | null = null;
  effect(() => {
    const id = wanted();
    // Kept while hidden, and asked again if it failed.
    if (id === null) {
      if (got()?.problem !== undefined) asked = null;
      return;
    }
    if (id === asked) return;
    asked = id;
    setGot(null);
    describe(id).then(
      (info) => {
        if (asked === id) setGot({ of: id, info });
      },
      (e: unknown) => {
        if (asked === id) setGot({ of: id, problem: e instanceof Error ? e.message : String(e) });
      },
    );
  });
  const facts = (): Fact[] => {
    const info = got()?.info;
    return info ? factsOf(info, p.plays?.() ?? null) : [];
  };
  const note = () => {
    if (p.of() === null) return "Select a video to see its details.";
    const g = got();
    if (g?.problem !== undefined) return `The details couldn't be read: ${g.problem}`;
    return g ? "" : "Reading…";
  };
  const { across } = p;
  const w = across ? across.w : DETAILS_WIDTH;
  const inside = w - 32;
  const row = (f: () => Fact) => {
    const name = label({ text: () => f().name, size: 12, color: "$muted", ...(across ? { w: NAME_WIDTH } : {}) });
    const value = label({ text: () => f().lines.join("\n"), size: across ? 13 : 14, max_w: across ? inside - NAME_WIDTH : inside });
    return across ? hstack({ gap: 0, align: "start" }, name, value) : vstack({ gap: 2 }, name, value);
  };
  return scroll(
    {
      w,
      ...(across ? { h: across.h, gap: 8, padding: [0, 16] } : { gap: 12, padding: 16 }),
      class: "facts",
      hidden: () => !p.shown(),
    },
    label({ text: "Details", weight: "bold", size: 15 }),
    label({ text: note, size: 13, color: "$muted", max_w: inside, hidden: () => note() === "" }),
    each(facts, (f) => f.name, row, { gap: across ? 6 : 12 }),
  );
}

/** The button that shows and hides them. */
export function detailsButton(shown: () => boolean, toggle: () => void, hidden: () => boolean = () => false): UiNode {
  return button({ icon: "info", label: "Details", class: () => (shown() ? "on" : ""), onClick: toggle, hidden });
}
