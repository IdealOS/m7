// Enough Markdown for the preview: headings, paragraphs, lists, quotes, code,
// rules and images, line by line, with emphasis, strong, inline code, links and
// images inside them. The preview shows it as HTML in an `html` node, so it's
// turned into HTML here (`toHtml`); everything the note says is escaped, so the
// only HTML in the page is what this writes.
//
// Two link forms are the system's own: [text](doc:<id>) links to another
// document, and ![alt](blob:<sha-256>) shows an image stored as a blob.

export type Block =
  | { kind: "heading"; level: number; md: string }
  | { kind: "paragraph"; md: string }
  | { kind: "item"; ordered: boolean; depth: number; md: string }
  | { kind: "quote"; md: string }
  | { kind: "code"; text: string }
  | { kind: "rule" };

/** The blocks of `md`, in order, each with its inline Markdown as written. */
export function parse(md: string): Block[] {
  const blocks: Block[] = [];
  const lines = md.replace(/\r\n?/g, "\n").split("\n");
  let para: string[] = [];
  let quote: string[] = [];
  const flush = () => {
    if (para.length > 0) {
      blocks.push({ kind: "paragraph", md: para.join(" ") });
      para = [];
    }
    if (quote.length > 0) {
      blocks.push({ kind: "quote", md: quote.join(" ") });
      quote = [];
    }
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*(```|~~~)/.test(line)) {
      flush();
      const fence = line.trim().slice(0, 3);
      const code: string[] = [];
      for (i++; i < lines.length && !lines[i].trim().startsWith(fence); i++) code.push(lines[i]);
      blocks.push({ kind: "code", text: code.join("\n") });
      continue;
    }
    if (line.trim() === "") {
      flush();
      continue;
    }
    const heading = /^(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line);
    if (heading) {
      flush();
      blocks.push({ kind: "heading", level: heading[1].length, md: heading[2] });
      continue;
    }
    if (/^\s{0,3}([-*_])(\s*\1){2,}\s*$/.test(line)) {
      flush();
      blocks.push({ kind: "rule" });
      continue;
    }
    const item = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/.exec(line);
    if (item) {
      flush();
      const depth = Math.floor(item[1].replace(/\t/g, "  ").length / 2);
      blocks.push({ kind: "item", ordered: /\d/.test(item[2]), depth, md: item[3] });
      continue;
    }
    const q = /^\s*>\s?(.*)$/.exec(line);
    if (q) {
      if (para.length > 0) flush();
      quote.push(q[1]);
      continue;
    }
    if (quote.length > 0) flush();
    para.push(line.trim());
  }
  flush();
  return blocks;
}

/** `text` safe in HTML text and in a quoted attribute. */
export function escape(text: string): string {
  return text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
}

const LINK = /(!?)\[([^\]]*)\]\(([^)\s]*)\)/g;

// The page's HTML keeps only a `doc:` link that is a bare id, so a link to a
// place in a document (`doc:<id>#page=2&text=...`) goes into the page as
// `doc:<id>-at-<n>`: the n-th of `places`, where its whole target is kept.
const PLACED = /^doc:([0-9a-f-]{36})#./;
const STAND_IN = /^doc:([0-9a-f-]{36})-at-(\d+)$/;

/** The link that page link `href` stands for: the place it was written with
 * (from `places`, as `toHtml` filled them), or `href` itself. */
export function placedHref(href: string, places: readonly string[]): string {
  const m = STAND_IN.exec(href);
  const place = m ? places[Number(m[2])] : undefined;
  return place?.startsWith(`doc:${m![1]}#`) ? place : href;
}

/** A run of inline Markdown as HTML: code, images, links, strong, emphasis.
 * Links to places in documents are added to `places` (see `PLACED`). */
export function inlineHtml(md: string, places: string[] = []): string {
  // Code spans and links are taken out first, so marks inside them stay as
  // written; each comes back in place of a character no note has.
  const held: string[] = [];
  const hold = (html: string) => `\u0000${held.push(html) - 1}\u0000`;
  let out = md.trim().replace(/`([^`]+)`/g, (_, code: string) => hold(`<code>${escape(code)}</code>`));
  out = out.replace(LINK, (_, bang: string, label: string, target: string) =>
    bang
      ? hold(`<img src="${escape(target)}" alt="${escape(label)}">`)
      : hold(`<a href="${escape(PLACED.test(target) ? `${target.slice(0, 40)}-at-${places.push(target) - 1}` : target)}">${marks(escape(label))}</a>`),
  );
  out = marks(escape(out));
  return out.replace(/\u0000(\d+)\u0000/g, (_, i: string) => held[Number(i)]);
}

/** Strong (`**`, `__`) and emphasis (`*`, `_`, not inside a word) in escaped text. */
function marks(text: string): string {
  return text
    .replace(/(\*\*|__)(?=\S)(.+?)(?<=\S)\1/g, "<strong>$2</strong>")
    .replace(/(^|[^\w*])[*_](?=[^*_\s])([^*_]*?[^*_\s])[*_](?=[^\w*]|$)/g, "$1<em>$2</em>");
}

/** The preview's look: the system's sans, comfortable lines, quiet quotes. */
const STYLE = `
body { margin: 0; padding: 16px; font-family: sans-serif; font-size: 14px; line-height: 1.5; color: #1f2328; background: #ffffff; }
h1 { font-size: 26px; } h2 { font-size: 22px; } h3 { font-size: 19px; }
h4 { font-size: 17px; } h5 { font-size: 15px; } h6 { font-size: 14px; }
h1, h2, h3, h4, h5, h6 { margin: 18px 0 8px; line-height: 1.25; }
p, ul, ol, blockquote, pre { margin: 0 0 10px; }
ul, ol { padding-left: 22px; }
code { font-family: monospace; font-size: 13px; background: #eff1f3; border-radius: 4px; padding: 1px 4px; }
pre { background: #f6f8fa; border-radius: 6px; padding: 10px 12px; white-space: pre-wrap; }
pre code { background: none; padding: 0; }
blockquote { margin-left: 0; padding-left: 12px; border-left: 3px solid #d0d7de; color: #59636e; }
hr { border: none; border-top: 1px solid #d0d7de; margin: 16px 0; }
img { max-width: 100%; border-radius: 4px; }
a { color: #0969da; }
`;

/** `md` as an HTML page for the preview; the places its links name go in
 * `places`, for `placedHref`. */
export function toHtml(md: string, places: string[] = []): string {
  const out: string[] = [`<style>${STYLE}</style>`];
  // Open lists: each one's tag, the innermost last.
  const lists: string[] = [];
  const close = (depth: number) => {
    while (lists.length > depth) out.push(`</li></${lists.pop()}>`);
  };
  for (const b of parse(md)) {
    if (b.kind !== "item") close(0);
    switch (b.kind) {
      case "heading":
        out.push(`<h${b.level}>${inlineHtml(b.md, places)}</h${b.level}>`);
        break;
      case "paragraph":
        out.push(`<p>${inlineHtml(b.md, places)}</p>`);
        break;
      case "quote":
        out.push(`<blockquote>${inlineHtml(b.md, places)}</blockquote>`);
        break;
      case "code":
        out.push(`<pre><code>${escape(b.text)}</code></pre>`);
        break;
      case "rule":
        out.push("<hr>");
        break;
      case "item": {
        // As deep as it says, but never more than one deeper than the last.
        const depth = Math.min(b.depth, lists.length);
        const tag = b.ordered ? "ol" : "ul";
        if (depth + 1 === lists.length && lists[depth] !== tag) close(depth);
        if (depth + 1 > lists.length) {
          close(depth + 1);
          out.push(`<${tag}>`);
          lists.push(tag);
        } else {
          close(depth + 1);
          out.push("</li>");
        }
        // A task: its box, ticked or not.
        const task = /^\[([ xX])\]\s+(.*)$/.exec(b.md);
        out.push(task ? `<li>${task[1] === " " ? "☐" : "☑"} ${inlineHtml(task[2], places)}` : `<li>${inlineHtml(b.md, places)}`);
        break;
      }
    }
  }
  close(0);
  return out.join("\n");
}

/** The ids of the documents `md` links to, each once, in order. */
export function docLinks(md: string): string[] {
  // A link to a place in one (a PDF's page and text) links to it too.
  const ids = [...md.matchAll(/\]\(doc:([0-9a-f-]{36})(?:#[^)\s]*)?\)/g)].map((m) => m[1]);
  return [...new Set(ids)];
}

/** The blobs `md` shows as images, each once, in order. */
export function blobRefs(md: string): string[] {
  const hashes = [...md.matchAll(/\]\(blob:([0-9a-f]{64})\)/g)].map((m) => m[1]);
  return [...new Set(hashes)];
}

/** Those blobs as an `html` node's `images`. */
export function blobImages(md: string): Record<string, string> {
  return Object.fromEntries(blobRefs(md).map((h) => [`blob:${h}`, h]));
}

/** Whether `md` begins with its own title, as a heading. */
export function saysTitle(md: string, title: string): boolean {
  const first = parse(md)[0];
  return first?.kind === "heading" && first.md.trim() === title.trim();
}

/** The line that shows blob `hash` as an image, with `alt` as its text (on
 * one line, without the brackets that would end it early). */
export function imageLine(alt: string, hash: string): string {
  const clean = alt.replace(/[\r\n]+/g, " ").replace(/[[\]]/g, "").trim();
  return `![${clean}](blob:${hash})`;
}

/** Tags whose contents are never text. */
const SKIPPED = new Set(["script", "style", "head", "title", "template", "noscript", "svg", "iframe", "object"]);
/** Tags that start and end a block. */
const BLOCKS = new Set(["p", "div", "section", "article", "header", "footer", "table", "tr", "dl", "dt", "dd", "figure", "figcaption", "main", "nav", "aside"]);

/** Entity references a fragment is likely to hold, and numbered ones. */
function decode(text: string): string {
  const named: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };
  return text.replace(/&(#x[0-9a-f]+|#[0-9]+|[a-z]+);/gi, (all, e: string) => {
    if (e[0] === "#") {
      const n = e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
      return n > 0 && n <= 0x10ffff && !(n >= 0xd800 && n <= 0xdfff) ? String.fromCodePoint(n) : "";
    }
    return named[e.toLowerCase()] ?? all;
  });
}

/** `text` with what Markdown would read as markup escaped. */
const escapeMd = (text: string) => text.replace(/([\\`*_[\]<>])/g, "\\$1");

/**
 * Styled text pasted from elsewhere (the clipboard's `html`) as Markdown, for a
 * Markdown document: paragraphs, headings, lists, quotes, line breaks, bold,
 * italic, code and web links. It's read as text, never run or shown: tags it
 * doesn't know are dropped with their attributes, scripts and styles with their
 * contents, and links only kept to the web or an address.
 */
export function htmlToMarkdown(html: string): string {
  /** The blocks so far, each with whether it's a list item (those go on lines of their own, not apart). */
  const blocks: { text: string; item: boolean }[] = [];
  let line = "";
  /** What the line starts with: a list item's bullet. */
  let lead = "";
  /** Open lists: whether each is numbered, and its count so far. */
  const lists: { ordered: boolean; n: number }[] = [];
  let quote = 0;
  let pre = 0;
  let skip = 0;
  let heading = 0;
  /** Open links' targets (or null for one not kept), and where their text starts. */
  const links: { href: string | null; at: number }[] = [];
  const end = () => {
    const t = line
      .replace(/[ \t]+/g, " ")
      .replace(/ ?\n ?/g, "\n")
      .trim()
      .replace(/\\$/, "")
      .trimEnd();
    if (t !== "") {
      const prefix = "> ".repeat(quote) + (heading > 0 ? "#".repeat(heading) + " " : "") + lead;
      blocks.push({ text: prefix + t.replace(/\n/g, "\n" + "> ".repeat(quote) + " ".repeat(lead.length)), item: lead !== "" });
    }
    line = "";
    lead = "";
  };
  const tagRe = /<!--[\s\S]*?-->|<\/?([a-zA-Z][a-zA-Z0-9]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/g;
  let at = 0;
  const text = (t: string) => {
    if (skip > 0 || t === "") return;
    const d = decode(t);
    line += pre > 0 ? d : escapeMd(d.replace(/\s+/g, " "));
  };
  for (let m = tagRe.exec(html); m; m = tagRe.exec(html)) {
    text(html.slice(at, m.index));
    at = tagRe.lastIndex;
    const name = m[1]?.toLowerCase();
    if (!name) continue; // a comment
    const closing = m[0][1] === "/";
    if (SKIPPED.has(name)) {
      if (!m[0].endsWith("/>")) skip += closing ? (skip > 0 ? -1 : 0) : 1;
      continue;
    }
    if (skip > 0) continue;
    // A closing mark right after its opening one drops both: no empty bold.
    const mark = (s: string) => {
      const open = new RegExp(`(^|[^*\`])${s.replace(/\*/g, "\\*")}(\\s*)$`);
      if (closing && open.test(line)) line = line.replace(open, "$1$2");
      else line += s;
    };
    switch (name) {
      case "b":
      case "strong":
        mark("**");
        break;
      case "i":
      case "em":
        mark("*");
        break;
      case "code":
        if (pre === 0) mark("`");
        break;
      case "br":
        line += pre > 0 ? "\n" : "\\\n";
        break;
      case "a":
        if (!closing) {
          const href = /\bhref\s*=\s*("([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(m[2] ?? "");
          const target = href ? decode(href[2] ?? href[3] ?? href[4] ?? "").trim() : "";
          links.push({ href: /^(https?:|mailto:)/i.test(target) ? target : null, at: line.length });
          if (/^(https?:|mailto:)/i.test(target)) line += "[";
        } else {
          const l = links.pop();
          if (l?.href) line += `](${l.href.replace(/[()\s]/g, encodeURIComponent)})`;
        }
        break;
      case "h1":
      case "h2":
      case "h3":
      case "h4":
      case "h5":
      case "h6":
        end();
        heading = closing ? 0 : Number(name[1]);
        break;
      case "ul":
      case "ol":
        end();
        if (closing) lists.pop();
        else lists.push({ ordered: name === "ol", n: 0 });
        break;
      case "li":
        end();
        if (!closing) {
          const l = lists[lists.length - 1] ?? { ordered: false, n: 0 };
          l.n += 1;
          lead = "  ".repeat(Math.max(0, lists.length - 1)) + (l.ordered ? `${l.n}. ` : "- ");
        }
        break;
      case "blockquote":
        end();
        quote = Math.max(0, quote + (closing ? -1 : 1));
        break;
      case "pre":
        if (!closing) {
          end();
          pre = 1;
        } else if (pre > 0) {
          blocks.push({ text: "```\n" + line.replace(/^\n|\n$/g, "") + "\n```", item: false });
          line = "";
          pre = 0;
        }
        break;
      default:
        if (BLOCKS.has(name) || name === "hr" || name === "td" || name === "th") {
          if (name === "td" || name === "th") line += " ";
          else end();
        }
    }
  }
  text(html.slice(at));
  end();
  return blocks
    .map((b, i) => (i === 0 ? "" : b.item && blocks[i - 1].item ? "\n" : "\n\n") + b.text)
    .join("");
}
