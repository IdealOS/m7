import { highlightCode } from "@lezer/highlight";
import { GFM, parser } from "@lezer/markdown";
import type { SyntaxNode } from "@lezer/common";
import { Fragment, useMemo, useState, useSyncExternalStore } from "react";
import type { ReactNode } from "react";
import { Link } from "react-aria-components";
import { codeClasses, languageNamed } from "./noteStyle.ts";
import type { NoteText } from "./noteText.ts";

/** What a note's links and pictures need. */
export interface Follow {
  /** Opens a web or email address in the Mac's own app for it. */
  onOpenLink(url: string): void;
  /** Shows another document, which a note links to as `doc:<id>`. */
  onOpenDoc(id: string): void;
  /** Where the picture that's blob `hash` can be loaded from. */
  pictureUrl(hash: string): string;
}

interface Props extends Follow {
  text: NoteText;
}

/** A Markdown note as it reads, rather than as it's written. */
export function NotePreview({ text, onOpenLink, onOpenDoc, pictureUrl }: Props) {
  const { value } = useSyncExternalStore(text.subscribe, text.shown);
  // Only what changes with the text, or a long note would be read again as the clock ticks.
  const read = useMemo(() => readMarkdown(value), [value]);
  return (
    // It takes the focus, so the keyboard can scroll it.
    <article className="note-page" aria-label="Preview" tabIndex={0}>
      {value.trim() ? (
        <Blocks of={read.top} from={read} follow={{ onOpenLink, onOpenDoc, pictureUrl }} />
      ) : (
        <p className="empty">Nothing to preview yet.</p>
      )}
    </article>
  );
}

const markdown = parser.configure(GFM);

/** A note read as Markdown. */
interface Read {
  text: string;
  top: SyntaxNode;
  /** The addresses that `[text][name]` links to, by name. */
  addresses: Map<string, string>;
}

/** Names of addresses are the same whatever their case and spaces. */
const nameOf = (label: string) =>
  label
    .replace(/^\[|\]$/g, "")
    .trim()
    .replace(/\s+/g, " ")
    .toLowerCase();

/** An address as it's written, without its `<>` and backslashes. */
const addressOf = (written: string) => written.replace(/^<|>$/g, "").replace(/\\([!-/:-@[-`{-~])/g, "$1");

function readMarkdown(text: string): Read {
  const tree = markdown.parse(text);
  const addresses = new Map<string, string>();
  tree.iterate({
    enter: ({ name, node }) => {
      if (name !== "LinkReference") return;
      const [label, url] = [node.getChild("LinkLabel"), node.getChild("URL")];
      if (!label || !url) return;
      const called = nameOf(text.slice(label.from, label.to));
      if (!addresses.has(called)) addresses.set(called, addressOf(text.slice(url.from, url.to)));
    },
  });
  return { text, top: tree.topNode, addresses };
}

function children(node: SyntaxNode): SyntaxNode[] {
  const all: SyntaxNode[] = [];
  for (let c = node.firstChild; c; c = c.nextSibling) all.push(c);
  return all;
}

interface PartProps {
  of: SyntaxNode;
  from: Read;
  follow: Follow;
}

/** The blocks in a document, a quote or a list's item. */
function Blocks({ of, from, follow }: PartProps) {
  return children(of).map((c) => <Block key={c.from} of={c} from={from} follow={follow} />);
}

function Block({ of, from, follow }: PartProps): ReactNode {
  const part = { of, from, follow };
  const heading = /^(?:ATX|Setext)Heading([1-6])$/.exec(of.name);
  if (heading) {
    const Tag = `h${heading[1]}` as "h1";
    return (
      <Tag>
        <Inline {...part} />
      </Tag>
    );
  }
  switch (of.name) {
    case "Paragraph":
      return (
        <p>
          <Inline {...part} />
        </p>
      );
    case "Blockquote":
      return (
        <blockquote>
          <Blocks {...part} />
        </blockquote>
      );
    case "BulletList":
      return (
        <ul>
          <Blocks {...part} />
        </ul>
      );
    case "OrderedList": {
      const mark = of.firstChild?.getChild("ListMark");
      return (
        <ol start={mark ? parseInt(from.text.slice(mark.from, mark.to), 10) : 1}>
          <Blocks {...part} />
        </ol>
      );
    }
    case "ListItem":
      return (
        <li className={of.getChild("Task") ? "task" : undefined}>
          <Blocks {...part} />
        </li>
      );
    case "Task": {
      const mark = of.getChild("TaskMarker");
      const done = mark !== null && from.text.slice(mark.from, mark.to) !== "[ ]";
      return (
        <p>
          <span className={done ? "note-task done" : "note-task"} role="img" aria-label={done ? "Done" : "To do"} />
          <Inline {...part} />
        </p>
      );
    }
    case "FencedCode":
    case "CodeBlock":
      return <Code of={of} text={from.text} />;
    case "HorizontalRule":
      return <hr />;
    case "Table":
      return <Table {...part} />;
    case "HTMLBlock":
    case "ProcessingInstructionBlock":
      // As it's written: a note's HTML is never run.
      return <pre>{from.text.slice(of.from, of.to)}</pre>;
    default:
      // Marks, comments and the addresses that links name.
      return null;
  }
}

/** A block of code, coloured as in the note's own text if its language is known. */
function Code({ of, text }: { of: SyntaxNode; text: string }) {
  // Several, if it's in a quote.
  const code = of
    .getChildren("CodeText")
    .map((c) => text.slice(c.from, c.to))
    .join("");
  const info = of.getChild("CodeInfo");
  const language = info && languageNamed(text.slice(info.from, info.to));
  const parts: ReactNode[] = [];
  if (language) {
    highlightCode(
      code,
      language.parser.parse(code),
      codeClasses,
      (piece, classes) =>
        parts.push(
          classes ? (
            <span key={parts.length} className={classes}>
              {piece}
            </span>
          ) : (
            piece
          ),
        ),
      () => parts.push("\n"),
    );
  }
  return (
    <pre>
      <code>{language ? parts : code}</code>
    </pre>
  );
}

function Table({ of, from, follow }: PartProps) {
  const { text } = from;
  const head = of.getChild("TableHeader");
  const line = of.getChild("TableDelimiter");
  const aligned = (line ? text.slice(line.from, line.to) : "")
    .replace(/^\s*\||\|\s*$/g, "")
    .split("|")
    .map((c) => {
      const [start, end] = [c.trim().startsWith(":"), c.trim().endsWith(":")];
      return end ? (start ? "center" : "right") : undefined;
    });
  /** A row's cells. One that's empty isn't in the tree, only the bars around it. */
  const cells = (row: SyntaxNode) => {
    const found: (SyntaxNode | null)[] = [];
    let cell: SyntaxNode | null = null;
    children(row).forEach((c, n) => {
      if (c.name === "TableCell") cell = c;
      else if (n > 0) {
        found.push(cell);
        cell = null;
      }
    });
    return cell ? [...found, cell] : found;
  };
  const row = (r: SyntaxNode, Tag: "th" | "td") => {
    const there = cells(r);
    return aligned.map((textAlign, n) => {
      const cell = there[n];
      return (
        <Tag key={n} style={{ textAlign }}>
          {cell && <Inline of={cell} from={from} follow={follow} />}
        </Tag>
      );
    });
  };
  return (
    <div className="note-table">
      <table>
        <thead>
          <tr>{head && row(head, "th")}</tr>
        </thead>
        <tbody>
          {of.getChildren("TableRow").map((r) => (
            <tr key={r.from}>{row(r, "td")}</tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

interface InlineProps extends PartProps {
  /** Only what's between these, for the text of a link. */
  start?: number;
  end?: number;
}

/** Text with what's marked in it. */
function Inline({ of, from, follow, start = of.from, end = of.to }: InlineProps) {
  const parts: ReactNode[] = [];
  let at = start;
  for (const c of children(of)) {
    if (c.from < start || c.to > end) continue;
    parts.push(from.text.slice(at, c.from), <Marked key={c.from} of={c} from={from} follow={follow} />);
    at = c.to;
  }
  parts.push(from.text.slice(at, end));
  return parts;
}

/** The character that `&amp;` or `&#8212;` stands for. */
const entity = (written: string) =>
  new DOMParser().parseFromString(written, "text/html").documentElement.textContent ?? written;

function Marked({ of, from, follow }: PartProps): ReactNode {
  const part = { of, from, follow };
  const written = from.text.slice(of.from, of.to);
  switch (of.name) {
    case "Emphasis":
      return (
        <em>
          <Inline {...part} />
        </em>
      );
    case "StrongEmphasis":
      return (
        <strong>
          <Inline {...part} />
        </strong>
      );
    case "Strikethrough":
      return (
        <del>
          <Inline {...part} />
        </del>
      );
    case "InlineCode": {
      const [open, close] = of.getChildren("CodeMark");
      return <code>{open && close ? from.text.slice(open.to, close.from) : written}</code>;
    }
    case "HardBreak":
      return <br />;
    case "Escape":
      return written.slice(1);
    case "Entity":
      return entity(written);
    case "HTMLTag":
      return /^<br\s*\/?>$/i.test(written) ? <br /> : written;
    case "URL":
      return (
        <Address to={written} follow={follow}>
          {written}
        </Address>
      );
    case "Autolink": {
      const address = written.slice(1, -1);
      return (
        <Address to={address} follow={follow}>
          {address}
        </Address>
      );
    }
    case "Link":
    case "Image": {
      const [open, close] = of.getChildren("LinkMark");
      const url = of.getChild("URL");
      const label = of.getChild("LinkLabel");
      const inside = from.text.slice(open?.to ?? of.from, close?.from ?? of.to);
      const name = label && label.to - label.from > 2 ? from.text.slice(label.from, label.to) : inside;
      const to = url ? addressOf(from.text.slice(url.from, url.to)) : from.addresses.get(nameOf(name));
      // Brackets that aren't a link after all.
      if (to === undefined || !open || !close) return written;
      if (of.name === "Image") return <Picture to={to} alt={inside} follow={follow} />;
      return (
        <Address to={to} follow={follow}>
          <Inline {...part} start={open.to} end={close.from} />
        </Address>
      );
    }
    default:
      // The marks themselves, and comments.
      return null;
  }
}

/** The web or email address that `to` is, if it's one. */
function webAddress(to: string): string | null {
  if (/^(https?|mailto):/i.test(to)) return to;
  if (/^www\./i.test(to)) return `https://${to}`;
  return /^[^\s:/@]+@[^\s:/@]+\.[^\s:/@]+$/.test(to) ? `mailto:${to}` : null;
}

interface AddressProps {
  to: string;
  follow: Follow;
  children: ReactNode;
}

/** A link. It isn't the page's own, which would take the app's window there. */
function Address({ to, follow, children }: AddressProps) {
  const doc = /^doc:([0-9a-f-]{36})(#|$)/.exec(to)?.[1];
  const web = webAddress(to);
  // What it goes to can't be opened from here, as a file beside the note.
  if (!doc && !web) return children;
  return (
    <span title={web ?? undefined}>
      <Link onPress={() => (web ? follow.onOpenLink(web) : doc && follow.onOpenDoc(doc))}>{children}</Link>
    </span>
  );
}

/** A picture kept with the note. One on the web is only linked to: loading it would tell
 * its site that the note was read. */
function Picture({ to, alt, follow }: { to: string; alt: string; follow: Follow }) {
  const [failed, setFailed] = useState(false);
  const hash = /^blob:([0-9a-f]{64})$/.exec(to)?.[1];
  if (hash && !failed) return <img src={follow.pictureUrl(hash)} alt={alt} onError={() => setFailed(true)} />;
  return (
    <Fragment>
      <Address to={to} follow={follow}>
        {alt || "Picture"}
      </Address>
      {hash && <span className="muted"> (picture not available)</span>}
    </Fragment>
  );
}
