// Writing on the clipboard: as HTML for other programs, and HTML from them as
// paragraphs. HTML is read as text, never run or shown: tags it doesn't know are dropped,
// and scripts and styles with what's in them.

import { address } from "./links.ts";
import { markers } from "./mirror.ts";
import { type Align, but, type Cell, cutRuns, type ListKind, newId, para, type Para, type Paras, PICTURE, PLAIN, type Run, textOf, tidy } from "./model.ts";
import { MOST as MOST_CELLS, MOST_COLUMNS, sections, type Tabled, type Tables } from "./tables.ts";
import { full, type Look, own, type StyleId } from "./styles.ts";

export const escape = (text: string): string =>
  text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

const TAGS: Readonly<Record<StyleId, string>> = { title: "h1", subtitle: "p", h1: "h1", h2: "h2", h3: "h3", body: "p", quote: "blockquote", code: "pre" };

function runHtml(style: StyleId, r: Run): string {
  const css: string[] = [];
  const l = r.look;
  if (l.font) css.push(`font-family:'${l.font.replace(/[^\w -]/g, "")}'`);
  if (l.size) css.push(`font-size:${l.size}pt`);
  if (l.color) css.push(`color:${l.color}`);
  if (l.highlight) css.push(`background-color:${l.highlight}`);
  if (l.bold === false) css.push("font-weight:normal");
  let html = escape(r.text);
  if (l.bold) html = `<b>${html}</b>`;
  if (full(style, l).italic) html = `<i>${html}</i>`;
  if (l.underline) html = `<u>${html}</u>`;
  if (l.strike) html = `<s>${html}</s>`;
  if (css.length > 0) html = `<span style="${css.join(";")}">${html}</span>`;
  return l.link ? `<a href="${escape(l.link)}">${html}</a>` : html;
}

/** `paras` as an HTML fragment. Pictures are left out: only this system has them. */
export function toHtml(paras: Paras, tables: Tables = {}): string {
  return sections(paras)
    .map((s) => {
      const table = tables[s.table ?? ""];
      if (!s.rows || !table) return textHtml(s.paras);
      const all = table.columns.reduce((n, c) => n + c.w, 0);
      const cols = table.columns.map((c) => `<col style="width:${Math.round((c.w / all) * 1000) / 10}%">`).join("");
      const rows = s.rows.map((row, i) => {
        const tag = table.head && i === 0 ? 'th style="font-weight:normal"' : "td";
        return `<tr>${row.map((cell) => `<${tag}>${cellHtml(cell)}</${tag.slice(0, 2)}>`).join("")}</tr>`;
      });
      return `<table${table.bare ? "" : ' border="1" style="border-collapse:collapse"'}><colgroup>${cols}</colgroup>${rows.join("")}</table>`;
    })
    .join("");
}
/** A cell of one plain paragraph is only its words, as other programs have it. */
function cellHtml(paras: Paras): string {
  const [p] = paras;
  const plain = paras.length === 1 && p && !p.picture && !p.list && !p.align && p.style === "body";
  return plain ? p.runs.map((r) => runHtml(p.style, r)).join("") : textHtml(paras);
}
function textHtml(paras: Paras): string {
  const out: string[] = [];
  const lists: string[] = [];
  const close = (depth: number) => {
    while (lists.length > depth) out.push(`</li></${lists.pop()}>`);
  };
  for (const p of paras) {
    const inside = p.picture ? "" : p.runs.map((r) => runHtml(p.style, r)).join("");
    if (!p.list) {
      close(0);
      if (p.picture) continue;
      const align = p.align ? ` style="text-align:${p.align}"` : "";
      out.push(`<${TAGS[p.style]}${align}>${inside || "<br>"}</${TAGS[p.style]}>`);
      continue;
    }
    // As deep as it is, but never more than one deeper than the last.
    const depth = Math.min(p.level ?? 0, lists.length);
    const tag = p.list === "number" ? "ol" : "ul";
    close(depth + 1);
    if (lists[depth] !== undefined && lists[depth] !== tag) close(depth);
    if (lists.length > depth) out.push("</li>");
    else {
      out.push(`<${tag}>`);
      lists.push(tag);
    }
    out.push(`<li>${inside}`);
  }
  close(0);
  return out.join("");
}

/** The most HTML read, in characters. */
const MOST = 2_000_000;
/** Tags whose contents are never text. */
const SKIPPED = new Set(["script", "style", "head", "title", "template", "noscript", "svg", "iframe", "object"]);
const BLOCKS: Readonly<Record<string, StyleId>> = { h1: "h1", h2: "h2", h3: "h3", h4: "h3", h5: "h3", h6: "h3", blockquote: "quote", pre: "code" };
const PLAIN_BLOCKS = new Set(["p", "div", "section", "article", "header", "footer", "table", "tr", "dl", "dt", "dd", "figure", "figcaption", "main", "nav", "aside", "ul", "ol", "li", "hr"]);
const MARKS: Readonly<Record<string, Look>> = {
  b: { bold: true }, strong: { bold: true }, i: { italic: true }, em: { italic: true }, cite: { italic: true },
  u: { underline: true }, ins: { underline: true }, s: { strike: true }, strike: { strike: true }, del: { strike: true }, mark: { highlight: "#fff3a3" },
};
const NAMED: Readonly<Record<string, string>> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", ndash: "–", mdash: "—", hellip: "…", lsquo: "‘", rsquo: "’", ldquo: "“", rdquo: "”", bull: "•", copy: "©" };

function decode(text: string): string {
  return text.replace(/&(#x[0-9a-f]+|#[0-9]+|[a-z]+);/gi, (all, e: string) => {
    if (e[0] !== "#") return NAMED[e] ?? NAMED[e.toLowerCase()] ?? all;
    const n = /^#x/i.test(e) ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
    return n > 0 && n <= 0x10ffff && !(n >= 0xd800 && n <= 0xdfff) ? String.fromCodePoint(n) : "";
  });
}

/** What of a tag's `style` is kept: weight, slant and lines, not fonts, sizes or
 * colours, which are the page's it's from. */
function styled(attributes: string): Look {
  const css = /\bstyle\s*=\s*("([^"]*)"|'([^']*)')/i.exec(attributes);
  const s = decode(css?.[2] ?? css?.[3] ?? "").toLowerCase();
  const weight = /font-weight\s*:\s*(\w+)/.exec(s)?.[1];
  return {
    ...(weight ? { bold: weight === "bold" || weight === "bolder" || Number(weight) >= 600 } : {}),
    ...(/font-style\s*:\s*italic/.test(s) ? { italic: true } : {}),
    ...(/text-decoration[\w-]*\s*:[^;]*underline/.test(s) ? { underline: true } : {}),
    ...(/text-decoration[\w-]*\s*:[^;]*line-through/.test(s) ? { strike: true } : {}),
  };
}

/** How a tag says its text is aligned, if not to the left. */
function aligned(attributes: string): Align | undefined {
  const to = /(?<![\w-])(?:text-)?align\s*[:=]\s*["']?\s*(center|right|justify)\b/i.exec(attributes)?.[1]?.toLowerCase();
  return to as Align | undefined;
}

/** Where an `<a>` goes, if that's an address there can be here, and what of its style is
 * kept: links are underlined as it is. */
function anchor(attributes: string): Look {
  const href = /(?:^|\s)href\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))/i.exec(attributes);
  const link = address(decode(href?.[1] ?? href?.[2] ?? href?.[3] ?? "").trim());
  const { underline, ...look } = styled(attributes);
  return link ? { ...look, link } : { ...look, ...(underline ? { underline } : {}) };
}

const TAG = /<!--[\s\S]*?-->|<!?\/?([a-zA-Z][a-zA-Z0-9]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/g;

/** A table of the HTML that's one here: where each of its cells goes, in the order they come. */
interface Found {
  readonly columns: number;
  readonly rows: number;
  readonly head: boolean;
  readonly cells: readonly (readonly [number, number])[];
  readonly widths: readonly number[];
}
/** The tables in `html` by where they start. One with another in it is there to lay a page
 * out, one with a single column is only text, and one too large isn't made: they're read
 * as text. */
function tablesOf(html: string): Map<number, Found> {
  const out = new Map<number, Found>();
  type Open = { at: number; holds: boolean; row: number; column: number; taken: Set<string>; cells: [number, number][]; columns: number; plain: boolean; first: number; widths: number[] };
  const open: Open[] = [];
  const count = (attributes: string, what: string) => Math.max(1, Math.min(1000, Number(new RegExp(`\\b${what}\\s*=\\s*["']?(\\d+)`, "i").exec(attributes)?.[1] ?? 1)));
  for (const m of html.matchAll(TAG)) {
    const [name, closing, t] = [m[1]?.toLowerCase(), m[0][1] === "/", open.at(-1)];
    if (name === "table" && !closing) {
      if (t) t.holds = true;
      open.push({ at: m.index, holds: false, row: -1, column: 0, taken: new Set(), cells: [], columns: 0, plain: false, first: 0, widths: [] });
    } else if (name === "table" && t) {
      open.pop();
      const rows = t.row + 1;
      if (t.holds || t.columns < 2 || t.columns > MOST_COLUMNS || t.columns * rows > MOST_CELLS) continue;
      const widths = t.widths.length === t.columns ? t.widths : Array.from({ length: t.columns }, () => 1);
      out.set(t.at, { columns: t.columns, rows, head: t.first > 0 && !t.plain, cells: t.cells, widths });
    } else if (closing || !t) continue;
    else if (name === "col") {
      // As a share, in px or in points: they're all the same kind in one table.
      const w = Number(/\bwidth\s*[:=]\s*["']?([\d.]+)/i.exec(m[2] ?? "")?.[1]);
      if (w > 0) for (let n = Math.min(count(m[2] ?? "", "span"), MOST_COLUMNS + 1); n > 0; n--) t.widths.push(w);
    } else if (name === "tr") {
      t.row++;
      t.column = 0;
    } else if (name === "td" || name === "th") {
      if (t.row < 0) t.row = 0;
      while (t.taken.has(`${t.row} ${t.column}`)) t.column++;
      t.cells.push([t.row, t.column]);
      if (t.row === 0) name === "th" ? t.first++ : (t.plain = true);
      // One over several is the first of them, and the others are empty.
      const [wide, tall] = [Math.min(count(m[2] ?? "", "colspan"), MOST_COLUMNS + 1), count(m[2] ?? "", "rowspan")];
      if (tall > 1) for (let r = 1; r < tall; r++) for (let c = 0; c < wide; c++) t.taken.add(`${t.row + r} ${t.column + c}`);
      t.column += wide;
      t.columns = Math.max(t.columns, t.column);
    }
  }
  return out;
}

/** An HTML fragment as paragraphs, with its tables; none if it has no text. */
export function fromHtml(html: string): Tabled {
  const found = tablesOf(html.slice(0, MOST));
  const tables: Record<string, Tables[string]> = {};
  /** The table being read, and what's in each cell so far. */
  let table: { is: Found; nth: number; cells: Para[][][] } | null = null;
  let depth = 0;
  let out: Para[] = [];
  /** The paragraphs outside the table. */
  let outside: Para[] = [];
  let runs: Run[] = [];
  let style: StyleId = "body";
  let skip = 0;
  let item = false;
  /** How a table's cell is aligned, and the paragraph in it. Outside one, text isn't. */
  let side: Align | undefined;
  let itsSide: Align | undefined;
  const lists: ListKind[] = [];
  const open: { tag: string; look: Look }[] = [];
  const look = (): Look => own(style, Object.assign({}, ...open.map((o) => o.look)) as Look);
  const end = () => {
    let done = tidy(runs);
    runs = [];
    if (style !== "code") {
      const text = textOf({ runs: done, end: PLAIN });
      const [lead, tail] = [text.length - text.trimStart().length, text.trimEnd().length];
      done = tail <= lead ? [] : cutRuns(done, Array.from(text.slice(0, lead)).length, Array.from(text.slice(0, tail)).length);
    }
    if (done.length === 0) return;
    const level = lists.length - 1;
    out.push(para({ style, runs: done, end: done.at(-1)!.look, ...((itsSide ?? side) ? { align: itsSide ?? side } : {}), ...(item && level >= 0 ? { list: lists[level]!, ...(level > 0 ? { level: Math.min(level, 8) } : {}) } : {}) }));
    // Only an item's first paragraph has its bullet.
    item = false;
  };
  const text = (raw: string) => {
    if (skip > 0 || raw === "") return;
    const t = decode(raw).replaceAll(PICTURE, "");
    if (style === "code") {
      for (const [i, line] of t.replace(/\r\n?/g, "\n").split("\n").entries()) {
        if (i > 0) end();
        if (line) runs.push({ text: line, look: look() });
      }
      return;
    }
    const flat = t.replace(/[ \t\r\n\f]+/g, " ");
    const after = runs.at(-1)?.text.endsWith(" ") ?? true;
    const add = after ? flat.trimStart() : flat;
    if (add) runs.push({ text: add, look: look() });
  };
  const leaveCell = () => {
    end();
    [out, lists.length, item, style, side, itsSide] = [outside, 0, false, "body", undefined, undefined];
  };
  const leaveTable = () => {
    leaveCell();
    const { is, cells } = table!;
    table = null;
    const heading = open.findIndex((o) => o.tag === "cell");
    if (heading >= 0) open.splice(heading, 1);
    const id = newId();
    const columns = is.widths.map((w) => ({ id: newId(), w }));
    if (!cells.flat(2).some((p) => p.runs.length > 0)) return;
    tables[id] = { columns, ...(is.head ? { head: true } : {}) };
    for (const row of cells) {
      const r = newId();
      for (const [k, { id: column }] of columns.entries()) {
        const cell: Cell = { table: id, row: r, column };
        out.push(...(row[k]!.length > 0 ? row[k]!.map((p) => ({ ...p, cell })) : [para({ cell })]));
      }
    }
  };
  const tags = new RegExp(TAG);
  const from = html.slice(0, MOST);
  let at = 0;
  for (let m = tags.exec(from); m; m = tags.exec(from)) {
    text(from.slice(at, m.index));
    at = tags.lastIndex;
    const name = m[1]?.toLowerCase();
    if (!name) continue;
    const closing = m[0][1] === "/";
    if (SKIPPED.has(name)) {
      if (!m[0].endsWith("/>")) skip = Math.max(0, skip + (closing ? -1 : 1));
      continue;
    }
    if (skip > 0) continue;
    if (name === "table" && table) {
      if (closing && --depth === 0) leaveTable();
      continue;
    }
    if (name === "table" && !closing && found.has(m.index)) {
      end();
      const is = found.get(m.index)!;
      table = { is, nth: 0, cells: Array.from({ length: is.rows }, () => Array.from({ length: is.columns }, () => [])) };
      [depth, outside, lists.length, item, style] = [1, out, 0, false, "body"];
      continue;
    }
    if (table && (name === "td" || name === "th" || name === "tr")) {
      leaveCell();
      const at = !closing && name !== "tr" ? table.is.cells[table.nth++] : undefined;
      if (at) out = table.cells[at[0]]![at[1]]!;
      // Headings are bold in other programs without saying so.
      const was = open.findIndex((o) => o.tag === "cell");
      if (was >= 0) open.splice(was, 1);
      if (at) {
        open.unshift({ tag: "cell", look: { ...(name === "th" ? { bold: true } : {}), ...styled(m[2] ?? "") } });
        side = aligned(m[2] ?? "");
      }
      continue;
    }
    if (name === "br") {
      if (runs.length > 0) end();
      continue;
    }
    const block = BLOCKS[name];
    if (block || PLAIN_BLOCKS.has(name)) {
      end();
      itsSide = table && !closing ? aligned(m[2] ?? "") : undefined;
      if (name === "ul" || name === "ol") {
        if (closing) lists.pop();
        else lists.push(name === "ol" ? "number" : "bullet");
        item = false;
      } else if (name === "li") item = !closing;
      if (block) style = closing ? "body" : block;
      continue;
    }
    if (name === "td" || name === "th") {
      if (closing) runs.push({ text: "\t", look: PLAIN });
      continue;
    }
    if (closing) {
      const i = open.findLastIndex((o) => o.tag === name);
      if (i >= 0) open.splice(i, 1);
    } else if ((MARKS[name] || name === "span" || name === "font" || name === "a") && !m[0].endsWith("/>")) {
      open.push({ tag: name, look: name === "a" ? anchor(m[2] ?? "") : { ...MARKS[name], ...styled(m[2] ?? "") } });
    }
  }
  text(from.slice(at));
  end();
  return { paras: out, tables };
}

/** Plain text as a table, if that's what it is: lines with as many tabs in each, as a
 * spreadsheet copies them. */
export function fromTabs(text: string): Tabled | null {
  const rows = text.replace(/\r\n?/g, "\n").replace(/\n$/, "").replaceAll(PICTURE, "").split("\n").map((l) => l.split("\t"));
  const wide = rows[0]!.length;
  if (rows.length < 2 || wide < 2 || wide > MOST_COLUMNS || rows.length * wide > MOST_CELLS || rows[0]![0] === "" || rows.some((r) => r.length !== wide)) return null;
  const table = newId();
  const columns = rows[0]!.map(() => ({ id: newId(), w: 1 }));
  const paras = rows.flatMap((r) => {
    const row = newId();
    return r.map((t, k) => para({ runs: t ? [{ text: t, look: PLAIN }] : [], cell: { table, row, column: columns[k]!.id } }));
  });
  return { paras, tables: { [table]: { columns } } };
}

/** `paras` as plain text, with a list's marks. A table's cells have tabs between them. */
export function toText(paras: Paras, marks: readonly string[]): string {
  const bare = (list: Paras) => list.map((p) => but(p, ["cell"]));
  if (paras.some((p) => p.cell)) {
    const lines = sections(paras).map((s) => (s.rows ? s.rows.map((row) => row.map((c) => toText(bare(c), []).replace(/[\n\t]/g, " ")).join("\t")).join("\n") : toText(s.paras, markers(s.paras))));
    return lines.join("\n");
  }
  return paras.map((p, i) => (p.picture ? "" : `${marks[i] ? `${"  ".repeat(p.level ?? 0)}${marks[i]} ` : ""}${textOf(p)}`)).join("\n");
}
