// One open document: a toolbar, its title, format and tags, the find bar, the
// body (bound to the document), a preview or history beside it, and a status line
// with counts and the caret's line and column. Focus mode hides all but the body
// and the status line.
//
// Code (a format in a language) is edited as code: numbered lines, Tab and
// Enter keeping indents in the document's indent (chosen in the status line,
// or guessed from its text), Go to Line, and a list of what the code defines
// (Symbols, which lists Markdown's headings too). Comments, moving lines and
// brackets are the text area's own (the compositor's code actions).

import { button, db, effect, hstack, label, menu, onCleanup, printing, select, signal, textArea, textControl, textField, untrack, vstack, type AppAction, type Doc, type RemoteServer, type UiNode } from "@idealos/sdk";
import { findBar } from "./find.ts";
import { historyPanel } from "./history.ts";
import { formatName, formatNamed, formatOf, FORMATS, isCode, syntaxOf, titleOf } from "./library.ts";
import { parseTags, retagged, sameTags, tagsOf } from "./tags.ts";
import { blobImages, blobRefs, docLinks, htmlToMarkdown, imageLine, saysTitle } from "./markdown.ts";
import { picker, type Choice } from "./picker.ts";
import { remoteStatus } from "./remote.ts";
import { page, preview } from "./preview.ts";
import { changeBetween, counts, lineCol, onOwnLine, spliced, type Range } from "./text.ts";
import { chosenIndent, guessIndent, indentName, indentNamed, indentUnit, indexAt, INDENTS, parseLineCol, symbolsOf, type Indent } from "./code.ts";
import { countText } from "../../../sdk/src/count.ts";

export type Mode = "sans" | "serif" | "mono";
export type Panel = "none" | "preview" | "history";

const MODES: readonly (readonly [Mode, string])[] = [
  ["sans", "Sans"],
  ["serif", "Serif"],
  ["mono", "Monospace"],
];
const LINK = "Link to a document…";
const IMAGE = "Image…";

export interface PaneProps {
  id: string;
  doc: () => Doc | undefined;
  docs: () => Doc[];
  mode: () => Mode;
  setMode: (m: Mode) => void;
  panel: () => Panel;
  setPanel: (p: Panel) => void;
  focusMode: () => boolean;
  setFocusMode: (on: boolean) => void;
  remove: (id: string) => void;
  open: (id: string) => void;
  /** The servers a remote document's file may be on, to say which. */
  servers: () => RemoteServer[];
  /** Whether the window's document list shows, and showing or hiding it. */
  listShown: () => boolean;
  toggleList: () => void;
  fail: (e: Error) => void;
  /** Told what can be done to the document shown, and none when it's gone. */
  onActions: (actions: () => AppAction[]) => void;
}

/** How long typing tags pauses before they're saved. */
const SAVE_TAGS_AFTER = 1000;

/** What was typed in the tags field: not saved yet, a change to the tags that
 * were there `from` the start; on its way; or saved. */
type TypedTags =
  | { state: "typing"; text: string; from: string[] }
  | { state: "saving"; text: string; want: string[] }
  | { state: "saved"; text: string };

const str = (v: unknown) => (typeof v === "string" ? v : "");
const same = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((x, i) => x === b[i]);

export function documentPane(p: PaneProps): UiNode {
  const { id, fail } = p;
  const [text, setText] = signal(str(untrack(p.doc)?.data.body));
  const [selection, setSelection] = signal<Range>([0, 0]);
  const [finding, setFinding] = signal(false);
  const [picking, setPicking] = signal<"link" | "image" | "symbols" | null>(null);
  const [images, setImages] = signal<Choice[]>([]);
  const body = textControl();
  const findField = textControl();
  const format = () => {
    const d = p.doc();
    return d ? formatOf(d) : "plain";
  };
  const markdown = () => format() === "markdown";
  const code = () => isCode(format());
  // The indent: the one chosen for the document, or else guessed from its text,
  // once for each format (guessing as it's typed would change it underfoot).
  const guessed = new Map<string, Indent>();
  const indent = (): Indent => {
    const d = p.doc();
    const f = format();
    const mine = d ? chosenIndent(d) : undefined;
    if (mine) return mine;
    if (!guessed.has(f)) guessed.set(f, guessIndent(untrack(text), f));
    return guessed.get(f)!;
  };
  const chooseIndent = (name: string) => {
    const i = indentNamed(name);
    if (i !== undefined) void db.update(id, { indent: i }).catch(fail);
  };
  const plain = () => p.focusMode();

  // The body as shown: its text area reports each change, its own and others'.
  // Changes the app makes wait for the text area to show them.
  const waiting: { want: string; done: () => void }[] = [];
  const onBody = (t: string) => {
    setText(t);
    for (const w of waiting.filter((w) => w.want === t)) {
      waiting.splice(waiting.indexOf(w), 1);
      w.done();
    }
  };
  const shows = (want: string) =>
    new Promise<void>((resolve) => {
      if (untrack(text) === want) return resolve();
      waiting.push({ want, done: resolve });
      setTimeout(() => resolve(), 2000); // someone else changed it meanwhile
    });

  /** Replace ranges of the body, last first so earlier positions hold. One
   * Command-Z undoes them all. */
  const replace = async (ranges: readonly Range[], with_: string) => {
    let want = untrack(text);
    const sets: number[] = [];
    for (const [s, e] of [...ranges].reverse()) {
      sets.push(await db.splice(id, "body", s, e - s, with_));
      want = spliced(want, s, e - s, with_);
    }
    body.addUndo(sets);
    await shows(want);
  };

  /** Type \`s\` over the body's selection (on a line of its own with \`ownLine\`),
   * then go back to the body. */
  const insert = async (piece: string, ownLine = false) => {
    const [a, b] = selection();
    const [start, end] = [Math.min(a, b), Math.max(a, b)];
    const s = ownLine ? onOwnLine(untrack(text), start, end, piece) : piece;
    body.addUndo([await db.splice(id, "body", start, end - start, s)]);
    await shows(spliced(untrack(text), start, end - start, s));
    const after = start + [...s].length;
    body.select(after, after);
    body.focus();
  };

  /** Make the document what a version's data says, as splices (undoable). */
  const restore = async (data: Record<string, unknown>) => {
    const now = (await db.get(id)).data;
    const sets: number[] = [];
    for (const path of ["title", "body"]) {
      const c = changeBetween(str(now[path]), str(data[path]));
      if (c.delete > 0 || c.insert !== "") sets.push(await db.splice(id, path, c.at, c.delete, c.insert));
    }
    const patch: Record<string, unknown> = {};
    if ((data.format ?? "plain") !== (now.format ?? "plain")) patch.format = data.format ?? "plain";
    if (JSON.stringify(data.tags ?? []) !== JSON.stringify(now.tags ?? [])) patch.tags = data.tags ?? [];
    if (Object.keys(patch).length > 0) await db.update(id, patch);
    // Command-Z in the body undoes the whole restore, title included.
    body.addUndo(sets);
    return sets;
  };

  // Keep the document's links and images in step with what the body refers to,
  // a moment after typing settles, so backlinks work and the blobs are kept.
  let refsTimer = -1;
  effect(() => {
    const t = text();
    clearTimeout(refsTimer);
    refsTimer = setTimeout(() => {
      const d = untrack(p.doc);
      if (!d) return;
      const links = docLinks(t).filter((l) => l !== id);
      const blobs = blobRefs(t);
      const had = (key: string, inner: string) =>
        (Array.isArray(d.data[key]) ? (d.data[key] as Record<string, unknown>[]) : []).map((x) => str(x?.[inner]));
      if (same(links, had("links", "$link")) && same(blobs, had("images", "$blob"))) return;
      db.update(id, { links: links.map((l) => ({ $link: l })), images: blobs.map((h) => ({ $blob: h })) }).catch(fail);
    }, 800);
  });
  onCleanup(() => clearTimeout(refsTimer));

  // Counts a moment after typing settles; the caret's place at once.
  const [count, setCount] = signal(counts(untrack(text)));
  let countTimer = -1;
  effect(() => {
    const t = text();
    clearTimeout(countTimer);
    countTimer = setTimeout(() => setCount(counts(t)), 150);
  });
  onCleanup(() => clearTimeout(countTimer));
  const status = () => {
    const { words, chars } = count();
    const { line, col } = lineCol(text(), selection()[1]);
    const [a, b] = selection();
    const picked = Math.abs(b - a);
    const s = (n: number, one: string) => countText(n, one, `${one}s`);
    return `${s(words, "word")} · ${s(chars, "character")} · Line ${line}, Column ${col}${picked ? ` · ${s(picked, "character")} selected` : ""}`;
  };

  // Tags are saved once typing them pauses, on Enter, or when another document is
  // shown (a field can't tell that it's been left). What was typed stays as it is
  // in the field, a comma at its end and all, until the tags change elsewhere.
  const [typedTags, setTypedTags] = signal<TypedTags | null>(null);
  const tagsNow = () => {
    const d = p.doc();
    return d ? tagsOf(d) : [];
  };
  let tagsTimer = -1;
  const saveTags = () => {
    clearTimeout(tagsTimer);
    const t = untrack(typedTags);
    if (t?.state !== "typing") return;
    const want = retagged(untrack(tagsNow), t.from, parseTags(t.text));
    const saved: TypedTags = { state: "saved", text: t.text };
    if (sameTags(want, untrack(tagsNow))) return setTypedTags(saved);
    const saving: TypedTags = { state: "saving", text: t.text, want };
    setTypedTags(saving);
    db.update(id, { tags: want }).then(
      // The document itself follows in a moment.
      () => setTimeout(() => untrack(typedTags) === saving && setTypedTags(saved), 1000),
      (e: Error) => {
        // Still to be saved: with the next key, or Enter.
        if (untrack(typedTags) === saving) setTypedTags(t);
        fail(e);
      },
    );
  };
  onCleanup(saveTags);

  const togglePanel = (which: Panel) => p.setPanel(p.panel() === which ? "none" : which);
  const openPicker = (which: "link" | "image") => {
    setPicking(which);
    if (which === "image")
      db.query({ type: "Image", limit: 500 }).then(
        (found) =>
          setImages(
            found.flatMap((d) => {
              // A WebP or GIF goes in as its display copy, which every app can draw.
              const hash = ((d.data.display ?? d.data.blob) as { $blob?: string } | undefined)?.$blob;
              const w = d.data.width;
              const caption = str(d.data.caption) || (typeof w === "number" ? `Image, ${w} × ${d.data.height}` : `Image ${hash?.slice(0, 8)}`);
              return hash ? [{ key: `${hash} ${caption}`, label: caption }] : [];
            }),
          ),
        fail,
      );
  };

  // Markdown prints as its preview looks, and anything else as it's written.
  const print = async () => {
    const d = untrack(p.doc);
    if (!d) return;
    const body = untrack(text);
    const title = titleOf(d);
    const what: printing.PrintPage = markdown()
      ? { title, html: await page(body), firstParty: true, images: blobImages(body) }
      : { title, text: body, font: isCode(format()) ? "mono" : p.mode() };
    await printing.print(markdown() && saysTitle(body, title) ? what : { ...what, heading: [] });
  };
  const askToPrint = () =>
    void print().catch((e: Error & { code?: string }) => {
      // Its dialog is up already.
      if (e.code !== "limit_exceeded") fail(new Error(`This document couldn't be ${e.code === "not_saved" ? "saved as a PDF" : "printed"}: ${e.message}`));
    });

  const openFind = () => {
    setGoing(false);
    setFinding(true);
    findField.focusAll();
  };

  // Go to Line: a line, or line:column, typed into a small field.
  const [going, setGoing] = signal(false);
  const [goProblem, setGoProblem] = signal("");
  const goField = textControl();
  const openGoTo = () => {
    setFinding(false);
    setGoProblem("");
    setGoing(true);
    goField.focus();
  };
  const closeGoTo = () => {
    setGoing(false);
    body.focus();
  };
  const goTo = (typed: string) => {
    const where = parseLineCol(typed);
    if (!where) return setGoProblem("Type a line number, or line:column.");
    const at = indexAt(untrack(text), where.line, where.col);
    closeGoTo();
    body.select(at, at);
  };
  // Symbols: what the code defines (or Markdown's headings), to go to one.
  const hasSymbols = () => code() || markdown();
  const symbolChoices = (): Choice[] =>
    symbolsOf(untrack(text), format()).map((s) => ({
      key: `${s.line}`,
      label: `${" ".repeat(Math.min(s.depth, 12))}${s.name}  ·  ${s.kind}, line ${s.line}`,
    }));
  const goToLine = (line: number) => {
    const at = indexAt(untrack(text), line, 1);
    body.select(at, at);
    body.focus();
  };
  p.onActions(() => [
    { id: "print", run: askToPrint },
    { id: "find", enabled: !plain(), run: openFind },
    { id: "editor.go-to-line", label: "Go to Line…", run: openGoTo },
    { id: "editor.symbols", label: "Symbols…", enabled: hasSymbols(), run: () => setPicking("symbols") },
  ]);
  onCleanup(() => p.onActions(() => []));

  const toolbar = hstack(
    { gap: 8, align: "center", hidden: plain },
    button({ icon: () => (p.listShown() ? "panel-left-close" : "panel-left-open"), label: "", onClick: p.toggleList }),
    button({ label: "Find", onClick: openFind }),
    button({ label: "Symbols", hidden: () => !hasSymbols(), onClick: () => setPicking("symbols") }),
    button({ label: "Preview", hidden: () => !markdown(), class: () => (p.panel() === "preview" ? "primary" : ""), onClick: () => togglePanel("preview") }),
    button({ label: "History", class: () => (p.panel() === "history" ? "primary" : ""), onClick: () => togglePanel("history") }),
    menu({ label: "Insert", options: [LINK, IMAGE], hidden: () => !markdown(), onChoose: (o) => openPicker(o === LINK ? "link" : "image") }),
    select({
      options: MODES.map(([, n]) => n),
      value: () => MODES.find(([m]) => m === p.mode())?.[1] ?? "Sans",
      onChange: (v) => p.setMode(MODES.find(([, n]) => n === v)?.[0] ?? "sans"),
    }),
    label({ text: "", grow: 1 }),
    button({ icon: "printer", label: "Print", onClick: askToPrint }),
    button({ label: "Focus", onClick: () => p.setFocusMode(true) }),
  );

  const heading = hstack(
    { gap: 8, align: "center", hidden: plain },
    textField({ bind: { doc: id, path: "title" }, placeholder: "Untitled", size: 18, grow: 1 }),
    select({
      options: FORMATS.map(([, name]) => name),
      value: () => {
        const d = p.doc();
        return formatName(d ? formatOf(d) : "plain");
      },
      onChange: (v) => {
        const f = formatNamed(v);
        if (f) void db.update(id, { format: f }).catch(fail);
      },
    }),
    button({ label: "Delete", onClick: () => p.remove(id) }),
  );

  const tags = textField({
    placeholder: "Tags, separated by commas",
    hidden: plain,
    value: () => {
      const t = typedTags();
      return t && (t.state !== "saved" || sameTags(parseTags(t.text), tagsNow())) ? t.text : tagsNow().join(", ");
    },
    onChange: (v) => {
      const t = untrack(typedTags);
      const from = t?.state === "typing" ? t.from : t?.state === "saving" ? t.want : untrack(tagsNow);
      setTypedTags({ state: "typing", text: v, from });
      clearTimeout(tagsTimer);
      tagsTimer = setTimeout(saveTags, SAVE_TAGS_AFTER);
    },
    onSubmit: saveTags,
  });

  const find = findBar({
    hidden: () => !finding(),
    text,
    selection,
    body,
    replace,
    control: findField,
    onClose: () => {
      setFinding(false);
      body.focus();
    },
  });

  const editor = hstack(
    { grow: 1, justify: "center", align: "stretch" },
    textArea({
      bind: { doc: id, path: "body" },
      placeholder: "Write here. It's saved as you go.",
      // Code is monospaced whatever the writing mode.
      class: () => `write-${isCode(format()) ? "mono" : p.mode()}${p.focusMode() ? "-big" : ""}`,
      // Markdown and code are styled as they're typed.
      syntax: () => syntaxOf(format()),
      lineNumbers: code,
      tabs: () => (code() ? indentUnit(indent()) : false),
      h: "fill",
      grow: 1,
      max_w: () => (p.focusMode() ? 760 : 100000),
      control: body,
      onChange: onBody,
      onSelect: setSelection,
      // Styled text comes here in Markdown, to keep its styles as Markdown.
      pasteHtml: markdown,
      // Only pictures, files or styled text come here (plain text the field
      // pastes itself): in Markdown pictures are shown, on their own lines, and
      // styled text becomes Markdown; elsewhere their text goes in instead.
      onPaste: (e) => {
        const md = e.html && markdown() ? htmlToMarkdown(e.html) : "";
        // Pictures among files copied in Files are shown too.
        const pictures = (e.files ?? []).filter((f) => ["image/png", "image/jpeg", "image/gif", "image/webp"].includes(f.mime));
        if (e.image && markdown()) void insert(imageLine(e.text, e.image.blob), true).catch(fail);
        else if (pictures.length > 0 && markdown()) void insert(pictures.map((f) => imageLine(f.name, f.blob)).join("\n"), true).catch(fail);
        else if (md !== "") void insert(md).catch(fail);
        else if (e.text !== "") void insert(e.text).catch(fail);
      },
    }),
  );

  const docChoices = () =>
    p.docs().filter((d) => d.id !== id).map((d) => ({ key: d.id, label: titleOf(d) }));

  return vstack(
    { gap: 8, padding: 12, grow: 1 },
    toolbar,
    heading,
    remoteStatus({ doc: p.doc, servers: p.servers, syntax: () => syntaxOf(format()), fail }),
    tags,
    find,
    hstack(
      { gap: 8, align: "center", hidden: () => !going() },
      label({ text: "Go to line" }),
      textField({ placeholder: "Line, or line:column", control: goField, w: 200, onChange: () => setGoProblem(""), onSubmit: goTo }),
      label({ text: goProblem, class: "err", grow: 1 }),
      button({ label: "Cancel", onClick: closeGoTo }),
    ),
    hstack(
      { grow: 1, gap: 12, align: "stretch" },
      editor,
      preview({ id, hidden: () => plain() || !markdown() || p.panel() !== "preview", text, doc: p.doc, docs: p.docs, open: p.open, fail }),
      historyPanel({ id, hidden: () => plain() || p.panel() !== "history", doc: p.doc, restore, fail }),
    ),
    hstack(
      { gap: 8, align: "center" },
      label({ text: status, size: 12, color: "$muted", grow: 1 }),
      menu({ label: () => indentName(indent()), options: INDENTS.map(([, n]) => n), hidden: () => !code(), onChoose: chooseIndent }),
      button({ label: "Leave focus mode", hidden: () => !p.focusMode(), onClick: () => p.setFocusMode(false) }),
    ),
    picker({
      title: () => ({ image: "Show an image", symbols: "Go to a symbol", link: "Link to a document" })[picking() ?? "link"],
      shown: () => picking() !== null,
      choices: () => ({ image: images, symbols: symbolChoices, link: docChoices })[picking() ?? "link"](),
      empty: () =>
        ({ image: "No images stored yet.", symbols: "Nothing defined here yet.", link: "No other documents yet." })[picking() ?? "link"],
      onCancel: () => setPicking(null),
      onPick: (key) => {
        const which = picking();
        setPicking(null);
        if (which === "symbols") {
          goToLine(Number(key));
        } else if (which === "link") {
          const d = p.docs().find((x) => x.id === key);
          void insert(`[${d ? titleOf(d) : "a document"}](doc:${key})`).catch(fail);
        } else {
          const [hash, ...caption] = key.split(" ");
          void insert(`![${caption.join(" ")}](blob:${hash})`, true).catch(fail);
        }
      },
    }),
  );
}
