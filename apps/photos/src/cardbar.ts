// The bar over the grid that offers a camera's card's new photos, follows the
// import, and offers Undo once it's done. It looks for drives every few
// seconds while Photos is open (as Files does); a drive is looked into once,
// when it's plugged in, and again after an import from it or its Undo.

import {
  button,
  hstack,
  label,
  onCleanup,
  progressBar,
  request,
  signal,
  stream,
  type BrowseResult,
  type DrivesResult,
  type ImportStatus,
  type UiNode,
  type UsbDrive,
} from "@idealos/sdk";
import { following, scanCard, sourceOf, stateText, type Browse, type Card, type CardState } from "./cards.ts";

const IMPORT = "import";
/** How often to look for a card plugged in or taken out. */
const DRIVES_EVERY_MS = 3000;
/** Browsing mounts the card, which can take a moment. */
const SLOW = { timeoutMs: 60_000 };

const browse: Browse = async (source, path) => (await request<BrowseResult>(IMPORT, "browse", { source, path }, SLOW)).entries;
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function cardBar(): UiNode {
  const [state, setState] = signal<CardState>({ kind: "none" });
  // The drives looked into, by serial, so each is looked into once.
  let known = new Set<string>();
  // Cards whose offer was turned down: not offered again until plugged in again.
  const declined = new Set<string>();

  const look = async (drive: UsbDrive) => {
    try {
      const card = await scanCard(drive, browse);
      // Only replace an offer or nothing: never an import under way or its Undo.
      if (card && card.paths.length > 0 && !declined.has(drive.serial) && ["none", "offer"].includes(state().kind)) {
        setState({ kind: "offer", card });
      }
    } catch (e) {
      console.error(`photos: looking at ${drive.serial}: ${message(e)}`);
    }
  };
  const lookForDrives = async () => {
    let drives: UsbDrive[];
    try {
      drives = (await request<DrivesResult>(IMPORT, "drives")).drives;
    } catch {
      return; // importd isn't there (yet): the next look tries again.
    }
    const now = new Set(drives.map((d) => d.serial));
    for (const serial of known) if (!now.has(serial)) declined.delete(serial);
    const s = state();
    // The card offered (or whose import ended) was taken out.
    if (s.kind !== "none" && s.kind !== "importing" && !now.has(s.card.drive.serial)) setState({ kind: "none" });
    for (const d of drives) if (!known.has(d.serial)) void look(d);
    known = now;
  };
  void lookForDrives();
  const timer = setInterval(() => void lookForDrives(), DRIVES_EVERY_MS);
  onCleanup(() => clearInterval(timer));

  let stopWatching = () => {};
  onCleanup(() => stopWatching());
  const start = async (card: Card) => {
    setState({ kind: "importing", card, done: 0, total: card.paths.length });
    try {
      const first = await request<ImportStatus>(IMPORT, "import", { source: sourceOf(card.drive), paths: card.paths }, SLOW);
      setState(following(card, first));
      if (!first.running) return;
      // importd tells each change as it happens, until this import ends.
      stopWatching = stream<ImportStatus>(
        IMPORT,
        "watch",
        null,
        (s) => {
          setState(following(card, s));
          if (!s.running) stopWatching();
        },
        (e) => e && setState({ kind: "failed", card, message: e.message }),
      );
    } catch (e) {
      setState({ kind: "failed", card, message: message(e) });
    }
  };
  const undo = async () => {
    const s = state();
    if (s.kind !== "imported" || s.changeSet === undefined) return;
    try {
      await request(IMPORT, "undo", { change_set: s.changeSet });
      setState({ kind: "none" });
      void look(s.card.drive); // its photos are new again
    } catch (e) {
      setState({ kind: "failed", card: s.card, message: message(e) });
    }
  };
  const done = () => {
    const s = state();
    if (s.kind === "offer") declined.add(s.card.drive.serial);
    setState({ kind: "none" });
  };

  const kind = () => state().kind;
  return hstack(
    { gap: 8, padding: [8, 16], align: "center", hidden: () => kind() === "none", class: "card-bar" },
    label({ text: () => stateText(state()), grow: 1, truncate: true, class: () => (kind() === "failed" ? "err" : "") }),
    progressBar({
      value: () => {
        const s = state();
        return s.kind === "importing" ? { done: s.done, total: s.total || null, unit: "items" } : null;
      },
      text: false,
      w: 160,
      hidden: () => kind() !== "importing",
    }),
    button({
      icon: "download",
      label: "Import",
      class: "primary",
      hidden: () => kind() !== "offer",
      onClick: () => {
        const s = state();
        if (s.kind === "offer") void start(s.card);
      },
    }),
    button({
      icon: "undo-2",
      label: "Undo",
      hidden: () => {
        const s = state();
        return s.kind !== "imported" || s.changeSet === undefined;
      },
      onClick: () => void undo(),
    }),
    button({ label: () => (kind() === "offer" ? "Not now" : "Done"), hidden: () => kind() === "importing", onClick: done }),
  );
}
