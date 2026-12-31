// Writing on the clipboard: as HTML for other programs, and HTML from them as
// paragraphs. HTML is read as text, never run or shown: tags it doesn't know are dropped,
// and scripts and styles with what's in them.

import { address } from "./links.ts";
import { cutRuns, type ListKind, para, type Para, type Paras, PICTURE, PLAIN, type Run, textOf, tidy } from "./model.ts";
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
export function toHtml(paras: Paras): string {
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

/** Where an `<a>` goes, if that's an address there can be here, and what of its style is
 * kept: links are underlined as it is. */
function anchor(attributes: string): Look {
  const href = /(?:^|\s)href\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))/i.exec(attributes);
  const link = address(decode(href?.[1] ?? href?.[2] ?? href?.[3] ?? "").trim());
  const { underline, ...look } = styled(attributes);
  return link ? { ...look, link } : { ...look, ...(underline ? { underline } : {}) };
}

/** An HTML fragment as paragraphs; none if it has no text. */
export function fromHtml(html: string): Paras {
  const out: Para[] = [];
  let runs: Run[] = [];
  let style: StyleId = "body";
  let skip = 0;
  let item = false;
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
    out.push(para({ style, runs: done, end: done.at(-1)!.look, ...(item && level >= 0 ? { list: lists[level]!, ...(level > 0 ? { level: Math.min(level, 8) } : {}) } : {}) }));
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
  const tags = /<!--[\s\S]*?-->|<!?\/?([a-zA-Z][a-zA-Z0-9]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/g;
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
    if (name === "br") {
      if (runs.length > 0) end();
      continue;
    }
    const block = BLOCKS[name];
    if (block || PLAIN_BLOCKS.has(name)) {
      end();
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
  return out;
}

/** `paras` as plain text, with a list's marks. */
export function toText(paras: Paras, marks: readonly string[]): string {
  return paras.map((p, i) => (p.picture ? "" : `${marks[i] ? `${"  ".repeat(p.level ?? 0)}${marks[i]} ` : ""}${textOf(p)}`)).join("\n");
}
