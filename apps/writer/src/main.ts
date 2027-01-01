// Writer: a word processor.
//
// On the left what's been written, most recently changed first. The one open has its
// tools over its pages (editor.ts). It's a Writing document, `{title, page, blocks: {id:
// paragraph}, order: [id]}`, saved as it's typed: paragraphs are kept by id, so edits on
// two devices merge paragraph by paragraph (model.ts, store.ts). What's placed on the
// pages is in `placed` and `stack` (placed.ts), and `sheets` is how many pages there are
// when no text flows on them. `tables` is how each table looks (tables.ts). `opening` is its first
// words, for the list to know an untitled one by.

import style from "./style.css";
import {
  agoText, button, colorPicker, db, dialog, each, effect, hstack, installedPalettes, label, listStatus, memo, onCleanup, opens, openWindow, request, select, signal, split, stored, untrack, virtualList, vstack, windowsKept,
  type AppAction, type Doc, type SavedWord,
} from "moxonkit";
import { type Checks, type Editor, editor, readChecks } from "./editor.ts";
import { asData, para, titleOf, WRITING } from "./model.ts";
import { CARDS, cardPage, cardText, kindsFor, pagesOf } from "./cards.ts";
import { type CardId, type Page, readPage, unitFor, usual } from "./paper.ts";
import { sheetPicture } from "./sheets.ts";

const WIDTH = 1220;
const HEIGHT = 820;
/** The list's share of the window. */
const LIST = 0.17;
const { locale } = new Intl.DateTimeFormat().resolvedOptions();

const [openId, setOpenId] = signal<string | null>(null);
const [now, setNow] = signal<Editor | null>(null);
let actions = (): AppAction[] => [];
/** One opened in the app, or open before a restart, comes before the last changed. */
let chosen = false;
const open = (id: string | null) => {
  chosen = true;
  setOpenId(id);
};

const kept = (await windowsKept())[0];
if (typeof kept === "string") open(kept);

const main = await openWindow(
  {
    title: "Writer",
    width: WIDTH,
    height: HEIGHT,
    style,
    keep: () => openId() ?? undefined,
    menu: [{ action: "new-document" }, { action: "writer.new-cards" }, { action: "find" }, { action: "writer.picture" }, { action: "writer.page-break" }, { action: "writer.section" }, { action: "writer.remove-page" }, { action: "writer.page-setup" }, { action: "writer.link" }, { action: "writer.open-link" }, { action: "writer.remove-link" }, { action: "writer.spelling" }, { action: "writer.next-misspelling" }, { action: "writer.export-pdf" }, { action: "writer.save-word" }, { action: "print" }, { action: "writer.delete" }],
    actions: () => [...actions(), ...(now()?.actions() ?? [])],
    onClose: () => {
      const e = now();
      if (!e?.unsaved()) return;
      void e.flush().finally(() => main.close());
      return false;
    },
  },
  () => {
    const writings = db.live({ type: WRITING, orderBy: [["$updated", "desc"]], limit: 2000, fields: ["title", "opening"] });
    onCleanup(() => writings.close());
    const [problem, setProblem] = signal("");
    const [confirming, setConfirming] = signal(false);
    const [time, setTime] = signal(Date.now());
    const clock = setInterval(() => setTime(Date.now()), 60_000);
    onCleanup(() => clearInterval(clock));
    const fail = (e: Error) => setProblem(e.message);
    /** The page a new document has. */
    const starts = stored<Page>("org.moxon-os.writer.page", (v) => (v === undefined ? usual(locale) : readPage(v)));
    const checks = stored<Checks>("org.moxon-os.writer.spelling", readChecks);
    const picker = colorPicker({ palettes: installedPalettes() });

    const current = memo(() => writings().find((d) => d.id === openId()));
    effect(() => {
      if (!chosen && writings.ready()) open(writings()[0]?.id ?? null);
    });
    /** The one just made: it opens ready to type in. */
    let made: string | null = null;
    const create = async (page = starts.value()) => {
      const pages = page.card ? pagesOf(page.card) : 1;
      const paras = Array.from({ length: pages }, (_, i) => para(i > 0 ? { break: true } : {}));
      made = (await db.put(WRITING, { title: "", page, ...asData(paras) })).id;
      open(made);
    };
    /** The kind of card being made, while it's chosen. */
    const kinds = kindsFor(unitFor(locale) === "cm" ? "a4" : "letter");
    const [kind, setKind] = signal<CardId>(kinds[0]!);
    const [making, setMaking] = signal(false);
    const remove = async () => {
      setConfirming(false);
      const id = openId();
      if (!id) return;
      open(writings().find((d) => d.id !== id)?.id ?? null);
      await db.remove(id);
    };
    actions = () => [
      { id: "new-document", label: "New Document", run: () => void create().catch(fail) },
      { id: "writer.new-cards", label: "New Cards or Labels…", run: () => setMaking(true) },
      { id: "writer.delete", label: "Delete Document…", enabled: current() !== undefined, run: () => setConfirming(true) },
    ];

    const row = (i: number) => {
      const d = () => writings()[i];
      const text = (of: (d: Doc) => string) => () => (d() ? of(d()!) : "");
      return vstack(
        { gap: 1, padding: [5, 12], hidden: () => d() === undefined },
        label({ text: text((x) => titleOf(x.data)), truncate: true }),
        label({ text: text((x) => agoText(x.updated, time())), size: 12, color: "$muted", truncate: true }),
      );
    };
    const list = vstack(
      { grow: 1, class: "side" },
      hstack(
        { gap: 8, padding: [8, 10, 8, 12], align: "center" },
        label({ text: "Documents", weight: "bold", grow: 1 }),
        button({ icon: "layout-grid", class: "flat", onClick: () => setMaking(true) }),
        button({ icon: "plus", class: "primary", onClick: () => void create().catch(fail) }),
      ),
      listStatus({ loading: writings.loading, empty: () => (writings.ready() && writings().length === 0 ? "Nothing written yet." : ""), padding: [4, 12] }),
      virtualList(
        {
          count: () => writings().length,
          rowHeight: 44,
          grow: 1,
          selectable: "single",
          selected: () => {
            const i = writings().findIndex((d) => d.id === openId());
            return i >= 0 ? [i] : [];
          },
          onSelectionChange: (rows) => {
            const d = writings()[rows[0] ?? -1];
            if (d && d.id !== openId()) open(d.id);
          },
        },
        row,
      ),
      label({ text: problem, class: "err", hidden: () => problem() === "" }),
    );

    /** The one open, once it's here. */
    const [loaded, setLoaded] = signal<Doc | null>(null);
    effect(() => {
      const id = openId();
      if (!id) return setLoaded(null);
      db.get(id).then((d) => untrack(openId) === id && setLoaded(d), fail);
    });
    const one = (doc: Doc) => {
      const e = editor({ doc, picker, starts, checks, locale, unit: unitFor(locale), exportPdf: (node, title, sheets) => main.exportCanvas(node, { format: "pdf", title, ...(sheets ? { sheets } : {}) }), saveWord: (id) => request<SavedWord>("import", "save_word", { doc: id }), onDelete: () => setConfirming(true) });
      setNow(e);
      if (doc.id === made) setTimeout(e.focus, 0);
      onCleanup(() => setNow((was) => (was === e ? null : was)));
      return e.node;
    };
    const right = vstack(
      { grow: 1 },
      each(() => (loaded() && current()?.id === loaded()!.id ? [loaded()!] : []), (d) => d.id, (d) => one(untrack(d)), { grow: 1, hidden: () => current() === undefined }),
      vstack(
        { grow: 1, align: "center", justify: "center", gap: 12, hidden: () => current() !== undefined || !writings.ready() },
        label({ text: "Write a letter, a report, or the next chapter.", color: "$muted" }),
        button({ icon: "plus", label: "New Document", class: "primary", onClick: () => void create().catch(fail) }),
      ),
    );
    const confirm = dialog(
      { hidden: () => !confirming(), onCancel: () => setConfirming(false), gap: 14, padding: 20, w: 400 },
      label({ text: () => `Delete “${titleOf(current()?.data ?? {})}”?`, size: 18, weight: "bold" }),
      hstack(
        { gap: 8, justify: "end" },
        button({ label: "Cancel", onClick: () => setConfirming(false) }),
        button({ label: "Delete", class: "danger", onClick: () => void remove().catch(fail) }),
      ),
    );
    const about = () => cardPage(kind()).card!;
    const cards = dialog(
      { hidden: () => !making(), onCancel: () => setMaking(false), gap: 14, padding: 20, w: 440 },
      label({ text: "New Cards or Labels", size: 18, weight: "bold" }),
      select({ options: kinds.map((k) => CARDS[k].name), value: () => CARDS[kind()].name, onChange: (n) => setKind(kinds.find((k) => CARDS[k].name === n)!) }),
      label({ text: () => cardText(about()), class: "hint" }),
      sheetPicture(() => (making() ? about() : undefined), () => pagesOf(about())),
      label({ text: "You write each card the right way up, at its real size. They’re put together on the sheet when you print.", class: "hint" }),
      hstack(
        { gap: 8, justify: "end" },
        button({ label: "Cancel", onClick: () => setMaking(false) }),
        button({ label: "Create", class: "primary", onClick: () => (setMaking(false), void create(cardPage(kind())).catch(fail)) }),
      ),
    );
    return vstack({ grow: 1 }, split({ ratio: LIST, grow: 1 }, list, right), confirm, cards, picker.node);
  },
);

const stop = opens.onOpen((doc, type) => {
  if (type !== WRITING) return;
  open(doc);
  void main.raise();
});
// Still listening, it would go on with no window, and show what it was sent nowhere.
void main.closed.then(stop);
