// Clipboard: what's been copied, newest first, kept across restarts.
//
// The compositor keeps each copy as a `Clip` document in the database (but
// secrets: what Passwords copies, or any item marked sensitive, is never kept).
// This app follows them with one live query: the list down the left, searchable,
// with the item on the clipboard now marked; the chosen one on the right in full.
// Copy (or Enter, or a double click) puts it back on the clipboard, where it
// becomes the newest again. Delete takes it out of history, and Clear History
// all of it; the database erases deleted clips for good after a week.

import style from "./style.css";
import {
  agoText,
  button,
  clipboard,
  CLIP_HISTORY,
  CLIP_TYPE,
  dateFormat,
  db,
  dialog,
  each,
  effect,
  findAction,
  hstack,
  image,
  label,
  listStatus,
  memo,
  numberText,
  onCleanup,
  openWindow,
  scroll,
  setClipboard,
  signal,
  split,
  textControl,
  textField,
  virtualList,
  vstack,
  type Clipboard,
} from "@idealos/sdk";
import { appName, appNames, clipboardOf, history, isCurrent, matching, pictureText, sizeText, subtitle, title, type Clip } from "./clips.ts";

/** A row: the item's first line, and where and when it was copied. */
const ROW = 52;

/** The item's picture as a list of none or one, so an image node exists only while there's a blob. */
const picture = (c: () => Clip | null | undefined) => () => {
  const i = c()?.image;
  return i ? [i] : [];
};

const searchField = textControl();

await openWindow({ title: "Clipboard", width: 860, height: 600, style, menu: [{ action: "find" }], actions: () => [findAction(searchField, "Find in Clipboard")] }, () => {
  const clipDocs = db.live({ type: CLIP_TYPE, orderBy: [["$created", "desc"]], limit: CLIP_HISTORY * 2 });
  const appDocs = db.live({ type: "App", limit: 200, fields: ["id", "name"] });
  onCleanup(() => {
    clipDocs.close();
    appDocs.close();
  });

  const [search, setSearch] = signal("");
  const [chosenKey, setChosenKey] = signal<string | null>(null);
  const [current, setCurrent] = signal<Clipboard | null>(null);
  const [problem, setProblem] = signal("");
  const [notice, setNotice] = signal("");
  const [confirming, setConfirming] = signal(false);
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 30_000);
  onCleanup(() => clearInterval(clock));

  const all = memo(() => history(clipDocs()));
  const shown = memo(() => matching(all(), search()));
  const names = memo(() => appNames(appDocs()));
  /** An item is chosen by its newest document, which stays its id until it's copied again. */
  const keyOf = (c: Clip) => c.ids[0]!;
  const chosen = (): Clip | null => {
    const list = shown();
    return list.find((c) => c.ids.includes(chosenKey() ?? "")) ?? list[0] ?? null;
  };

  // Each new clip means the clipboard changed: read what's on it, to mark it.
  const readClipboard = () =>
    void clipboard()
      .then(setCurrent)
      .catch(() => setCurrent(null));
  effect(() => {
    clipDocs();
    readClipboard();
  });

  const copy = async (c: Clip | null) => {
    if (!c) return;
    setProblem("");
    try {
      await setClipboard(clipboardOf(c));
      setNotice(c.truncated ? "Copied what history kept of it: it was cut short." : "Copied.");
      setChosenKey(null);
      readClipboard();
    } catch (err) {
      setProblem(`Couldn't copy it: ${(err as Error).message}`);
    }
  };
  const remove = async (c: Clip | null) => {
    if (!c) return;
    setProblem("");
    const list = shown();
    const i = list.indexOf(c);
    const next = list[i + 1] ?? list[i - 1];
    try {
      for (const id of c.ids) await db.remove(id);
      setChosenKey(next ? keyOf(next) : null);
      setNotice("");
    } catch (err) {
      setProblem(`Couldn't delete it: ${(err as Error).message}`);
    }
  };
  const clearAll = async () => {
    setConfirming(false);
    setProblem("");
    try {
      // Every clip, not only those shown: older copies of an item too.
      for (const d of clipDocs()) await db.remove(d.id);
      setNotice("");
    } catch (err) {
      setProblem(`Couldn't clear it: ${(err as Error).message}`);
    }
  };

  // --- The list ------------------------------------------------------------------

  const row = (i: number) => {
    const c = () => shown()[i];
    return hstack(
      { gap: 10, align: "center", padding: [0, 12], hidden: () => c() === undefined },
      vstack(
        { w: 36, h: 36, min_w: 36, align: "center", justify: "center", class: "thumb" },
        each(picture(c), (i) => i.blob, (i) => image({ blob: () => i().blob, w: 36, h: 36, fit: "cover", radius: 6 })),
        label({ text: "T", size: 15, weight: "bold", color: "$muted", hidden: () => !!c()?.image }),
      ),
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => (c() ? title(c()!) : ""), truncate: true }),
        label({ text: () => (c() ? subtitle(c()!, names(), agoText(c()!.copied, now())) : ""), size: 12, color: "$muted", truncate: true }),
      ),
      hstack({ class: "chip", padding: [2, 8], hidden: () => !c() || !isCurrent(c()!, current()) }, label({ text: "On the clipboard", size: 11 })),
    );
  };
  const emptiness = () => {
    if (!clipDocs.ready()) return "";
    if (all().length === 0) return "Nothing copied yet. What you copy shows here, except passwords.";
    if (shown().length === 0) return "Nothing copied matches.";
    return "";
  };
  const left = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: 10, align: "center" },
      label({ text: "Clipboard", size: 20, weight: "bold", grow: 1 }),
      button({ icon: "trash-2", label: "Clear History", onClick: () => setConfirming(true), hidden: () => all().length === 0 }),
    ),
    hstack({ padding: [0, 10, 6, 10] }, textField({ search: true, placeholder: "Search", control: searchField, value: search, onChange: setSearch, grow: 1 })),
    listStatus({ loading: clipDocs.loading, empty: emptiness, padding: [8, 12] }),
    virtualList(
      {
        count: () => shown().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const c = chosen();
          const i = c ? shown().indexOf(c) : -1;
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const c = shown()[rows[0] ?? -1];
          if (c) {
            setChosenKey(keyOf(c));
            setNotice("");
          }
        },
        onActivate: (i) => void copy(shown()[i] ?? null),
      },
      row,
    ),
    hstack(
      { padding: 10 },
      label({ text: () => `${numberText(all().length)} kept · passwords are never kept`, size: 12, color: "$muted", truncate: true, grow: 1 }),
    ),
  );

  // --- The chosen item -----------------------------------------------------------

  const it = () => chosen();
  const details = () => {
    const c = it();
    if (!c) return "";
    const where = c.app ? `Copied in ${appName(c.app, names())}` : "Copied";
    const when = dateFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(c.copied);
    return [`${where}, ${when}`, c.image ? pictureText(c) : "", sizeText(c)].filter(Boolean).join(" · ");
  };
  const right = vstack(
    { grow: 1, hidden: () => it() === null },
    hstack(
      { gap: 8, padding: [14, 16], align: "center" },
      label({ text: details, color: "$muted", size: 12, grow: 1, truncate: true }),
      button({ icon: "copy", label: "Copy", class: "primary", onClick: () => void copy(it()) }),
      button({ icon: "trash-2", label: "Delete", onClick: () => void remove(it()) }),
    ),
    hstack(
      { gap: 8, padding: [8, 16], align: "center", hidden: () => problem() === "" && notice() === "" && !it()?.truncated },
      label({ text: problem, class: "err", grow: 1, hidden: () => problem() === "" }),
      label({ text: () => notice() || "Only the first 128 KB of this was kept.", color: "$muted", grow: 1, hidden: () => problem() !== "" }),
    ),
    scroll(
      { grow: 1 },
      vstack(
        { gap: 16, padding: [8, 16, 16, 16] },
        each(picture(it), (i) => i.blob, (i) => image({ blob: () => i().blob, fit: "contain", w: 480, h: 320, radius: 6 })),
        label({ text: () => it()?.text ?? "", class: "content", selectable: true, hidden: () => (it()?.text ?? "") === "" }),
      ),
    ),
  );
  const nothing = vstack(
    { grow: 1, align: "center", justify: "center", hidden: () => it() !== null },
    label({ text: () => (all().length === 0 ? "" : "Choose something copied to see it here."), color: "$muted" }),
  );

  const confirm = dialog(
    { hidden: () => !confirming(), onCancel: () => setConfirming(false), gap: 14, padding: 20, w: 420 },
    label({ text: "Clear clipboard history?", size: 18, weight: "bold" }),
    label({ text: () => `All ${numberText(all().length)} items are taken out of history. What's on the clipboard now stays there.` }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: () => setConfirming(false) }),
      button({ label: "Clear History", class: "danger", onClick: () => void clearAll() }),
    ),
  );

  return vstack({ grow: 1 }, split({ ratio: 0.42, grow: 1 }, left, vstack({ grow: 1 }, right, nothing)), confirm);
});
