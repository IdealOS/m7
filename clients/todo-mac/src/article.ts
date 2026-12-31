// An article as the device keeps it: a simple HTML tree (simplehtml's `Doc`, src/tree.rs
// in moxonhq/simplehtml), its nodes in one list. The device made it from a stranger's
// page, in a sandbox. Here it's read into parts that Article.tsx draws as elements of its
// own: what the page looked like stays behind, but for bold, italics and lists' marks.

/** What a part is shown as. */
export type Tag =
  | "p"
  | "div"
  | "span"
  | "ul"
  | "ol"
  | "li"
  | "dl"
  | "dt"
  | "dd"
  | "table"
  | "caption"
  | "tbody"
  | "tr"
  | "td"
  | "th"
  | "blockquote"
  | "pre"
  | "code"
  | "hr"
  | "br"
  | "figure"
  | "figcaption"
  | "details"
  | "summary"
  | "em"
  | "strong"
  | "b"
  | "i"
  | "del"
  | "ins"
  | "sub"
  | "sup"
  | "mark"
  | "h2"
  | "h3"
  | "h4"
  | "h5"
  | "h6";

export type Part =
  | string
  | { is: "element"; tag: Tag; parts: Part[]; colSpan?: number; rowSpan?: number }
  | { is: "link"; to: string; parts: Part[] }
  /** A picture that came with the article. */
  | { is: "picture"; src: string; alt: string }
  /** One on the web, or something else the article doesn't hold: where it is, if that's known. */
  | { is: "elsewhere"; name: string; to: string | null };

type Fields = Record<string, unknown>;

const fields = (v: unknown): Fields => (v !== null && typeof v === "object" && !Array.isArray(v) ? (v as Fields) : {});
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const text = (v: unknown): string => (typeof v === "string" ? v : "");
/** Rust's enums: a name alone, or one with what it holds. */
const variant = (v: unknown): [string, unknown] => {
  if (typeof v === "string") return [v, null];
  return Object.entries(fields(v))[0] ?? ["", null];
};
const span = (v: unknown) => (typeof v === "number" && v > 1 ? Math.min(Math.floor(v), 100) : undefined);

/** The deepest a tree goes (simplehtml's own limit). */
const DEEPEST = 64;
const BOLD = 600;
const NUMBERED = ["Decimal", "LowerAlpha", "UpperAlpha", "LowerRoman", "UpperRoman"];
const PICTURES = ["image/png", "image/jpeg", "image/jpg", "image/gif"];

const INLINE: Record<string, Tag> = {
  Emphasis: "em",
  Strong: "strong",
  Deletion: "del",
  Insertion: "ins",
  Subscript: "sub",
  Superscript: "sup",
  Mark: "mark",
};

/** What's around a node, which its look comes from. */
interface Around {
  bold: boolean;
  italic: boolean;
  /** In a table of data, whose rows and cells are kept. One that only places things isn't. */
  table: boolean;
  /** In a link, which can't have another in it. */
  linked: boolean;
  depth: number;
}

/** The article in `tree`, or nothing if there's none in it. */
export function readArticle(tree: unknown): Part[] {
  const doc = fields(tree);
  const [nodes, links, styles, sets] = [doc.nodes, doc.links, doc.styles, doc.sets].map(list);
  // A damaged tree could hold a node twice over, and then again in each of those.
  const seen = new Set<number>();
  /** How a node looks in a wide window: its set's last style. */
  const styleOf = (node: Fields) => fields(styles[Number(list(sets[Number(node.style)]).at(-1))]);

  const children = (node: Fields, around: Around): Part[] =>
    list(node.children).flatMap((n) => (typeof n === "number" ? read(n, around) : []));

  const read = (n: number, around: Around): Part[] => {
    if (seen.has(n) || around.depth > DEEPEST) return [];
    seen.add(n);
    const node = fields(nodes[n]);
    const style = styleOf(node);
    if (style.display === "None" || style.visible === false) return [];
    const [kind, held] = variant(node.kind);
    const [role, level] = variant(node.role);
    if (kind === "Text") return around.table && !text(held).trim() ? [] : [text(held)];
    if (kind === "Break") return [{ is: "element", tag: "br", parts: [] }];
    if (kind === "Image") return picture(fields(held), around.linked);
    if (kind === "Placeholder") return [{ is: "elsewhere", name: text(held), to: null }];
    if (kind === "Column" || kind === "Dialog" || kind === "Popover") return [];

    const bold = Number(style.font_weight ?? 400) >= BOLD;
    const italic = style.italic === true;
    const link = typeof node.link === "number" && !around.linked ? text(links[node.link]) : "";
    const inside = { ...around, bold, italic, linked: around.linked || link !== "", depth: around.depth + 1 };
    const element = (tag: Tag, within: Partial<Around> = {}, more: object = {}): Part[] => {
      const parts = children(node, { ...inside, ...within });
      const linked: Part[] = link && parts.length > 0 ? [{ is: "link", to: link, parts }] : parts;
      return [{ is: "element", tag, parts: linked, ...more }];
    };

    if (kind === "Cell" && around.table) {
      const { colspan, rowspan } = fields(held);
      const tag = role === "ColumnHeader" || role === "RowHeader" ? "th" : "td";
      return element(tag, { table: false }, { colSpan: span(colspan), rowSpan: span(rowspan) });
    }
    if (kind === "Details") return element("details", { table: false });
    const own = INLINE[role];
    if (own) return element(own);
    switch (role) {
      case "Paragraph":
        return element("p");
      case "Heading":
        // The article's title is above it.
        return element(`h${Math.min(Math.max(Number(level) || 2, 2), 6)}` as Tag);
      case "List":
        return element(listTag(node));
      case "ListItem":
        return element("li");
      case "Term":
        return element("dt");
      case "Definition":
        return element("dd");
      case "Table":
        return element("table", { table: true });
      case "LayoutTable":
        return element("div", { table: false });
      case "Caption":
        return element(around.table ? "caption" : "figcaption", { table: false });
      case "Row":
        return element(around.table ? "tr" : "div");
      case "Blockquote":
        return element("blockquote");
      case "Code":
        return element(isBlock(style) ? "pre" : "code");
      case "Separator":
        return [{ is: "element", tag: "hr", parts: [] }];
      case "Figure":
        return element("figure");
      case "Button":
        return element("summary");
    }
    if (around.table && style.display === "TableRowGroup") return element("tbody");
    if (isBlock(style)) return element("div");
    const parts = element("span", {});
    if (italic && !around.italic) return [{ is: "element", tag: "i", parts }];
    if (bold && !around.bold) return [{ is: "element", tag: "b", parts }];
    return parts;
  };

  /** A list is numbered if its first item is. One without items has terms, and what they mean. */
  const listTag = (node: Fields): Tag => {
    const items = list(node.children).map((n) => fields(nodes[Number(n)]));
    const first = items.find((i) => variant(i.role)[0] === "ListItem");
    if (!first) return "dl";
    return NUMBERED.includes(text(styleOf(first).list_style)) ? "ol" : "ul";
  };

  return read(0, { bold: false, italic: false, table: false, linked: false, depth: 0 }).flatMap(unwrap);
}

/** Whether it's a block, rather than in a line of text. */
const isBlock = (style: Fields) =>
  !["Inline", "InlineBlock", "InlineFlex"].includes(typeof style.display === "string" ? style.display : "Inline");

function picture(image: Fields, linked: boolean): Part[] {
  // Behind its parent's content, and says nothing.
  if (image.background === true) return [];
  const alt = text(image.alt).trim();
  const [from, held] = variant(image.src);
  if (from === "Data") {
    const { mime, base64 } = fields(held);
    if (PICTURES.includes(text(mime)))
      return [{ is: "picture", src: `data:${text(mime)};base64,${text(base64)}`, alt }];
  }
  const to = from === "Remote" ? text(held) : "";
  // One that only counts who reads it.
  if (!to || Number(image.width ?? 99) <= 2 || Number(image.height ?? 99) <= 2) return [];
  return [{ is: "elsewhere", name: alt || "Picture", to: linked ? null : to }];
}

/** The page's own box around the article isn't wanted. */
const unwrap = (p: Part): Part[] =>
  typeof p === "object" && p.is === "element" && (p.tag === "div" || p.tag === "span") ? p.parts : [p];

/** Whether there's anything to read in `parts`. */
export function hasWords(parts: readonly Part[]): boolean {
  return parts.some((p) =>
    typeof p === "string" ? p.trim() !== "" : p.is === "picture" || p.is === "elsewhere" || hasWords(p.parts),
  );
}
