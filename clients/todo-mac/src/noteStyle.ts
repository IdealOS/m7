// How a note's text is styled as it's typed: Markdown and code, coloured as they are
// in the device's Editor (crates/compositor/src/syntax.rs), and all monospaced.
// Markdown's markup stays, muted; the colours are styles.css's `--syntax-*`.

import { cpp } from "@codemirror/lang-cpp";
import { css } from "@codemirror/lang-css";
import { go } from "@codemirror/lang-go";
import { javascript } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import { markdown } from "@codemirror/lang-markdown";
import { python } from "@codemirror/lang-python";
import { rust } from "@codemirror/lang-rust";
import { HighlightStyle, StreamLanguage, syntaxHighlighting } from "@codemirror/language";
import type { Language } from "@codemirror/language";
import { shell } from "@codemirror/legacy-modes/mode/shell";
import type { Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { Tag, styleTags, tagHighlighter, tags as t } from "@lezer/highlight";
import { Autolink, TaskList } from "@lezer/markdown";
import { isCode } from "../../../apps/editor/src/library.ts";
import type { Format } from "../../../apps/editor/src/library.ts";

const LANGUAGES: readonly { names: readonly string[]; language: Language }[] = [
  { names: ["rust", "rs"], language: rust().language },
  { names: ["javascript", "js", "jsx", "mjs"], language: javascript({ jsx: true }).language },
  { names: ["typescript", "ts", "tsx"], language: javascript({ jsx: true, typescript: true }).language },
  { names: ["python", "py"], language: python().language },
  { names: ["json"], language: json().language },
  { names: ["shell", "sh", "bash", "zsh", "console"], language: StreamLanguage.define(shell) },
  { names: ["css"], language: css().language },
  { names: ["c", "h", "cpp", "c++"], language: cpp().language },
  { names: ["go", "golang"], language: go().language },
];

/** The language called `name`, as a note's format or after a code fence. */
export const languageNamed = (name: string): Language | null =>
  LANGUAGES.find((l) => l.names.includes(name.trim().split(/\s/)[0].toLowerCase()))?.language ?? null;

// Markdown's parts that CodeMirror's own tags don't tell apart.
const listMark = Tag.define();
const inlineCode = Tag.define();
const codeInfo = Tag.define();
const address = Tag.define();

const markdownText = markdown({
  codeLanguages: languageNamed,
  completeHTMLTags: false,
  addKeymap: false,
  pasteURLAsLink: false,
  extensions: [
    TaskList,
    Autolink,
    {
      // What the Editor doesn't style. An underlined heading would have a line
      // jump in size on starting a list under it.
      remove: ["SetextHeading", "IndentedCode", "HTMLBlock", "HTMLTag", "LinkReference", "Entity"],
      props: [
        styleTags({
          "ListMark TaskMarker": listMark,
          InlineCode: inlineCode,
          CodeInfo: codeInfo,
          HorizontalRule: t.processingInstruction,
          // An address by itself is a link; one in a link is its markup.
          URL: t.link,
          "Link/URL Image/URL": address,
        }),
      ],
    },
  ],
});

const color = (name: string) => `var(--syntax-${name})`;
const muted = { color: "var(--muted)", fontWeight: "normal", fontStyle: "normal", textDecoration: "none" };

/** Code's parts, by the name of their colour. */
const CODE = [
  { tag: [t.keyword, t.bool, t.null, t.self, t.atom], name: "keyword" },
  { tag: [t.string, t.special(t.string), t.regexp, t.character], name: "string" },
  { tag: t.comment, name: "comment" },
  { tag: t.number, name: "number" },
  { tag: [t.typeName, t.className, t.namespace], name: "type" },
  {
    tag: [
      t.function(t.variableName),
      t.function(t.propertyName),
      t.function(t.definition(t.variableName)),
      t.macroName,
    ],
    name: "function",
  },
];
/** The same for code outside an editor: styles.css has the classes. */
export const codeClasses = tagHighlighter(CODE.map(({ tag, name }) => ({ tag, class: `code-${name}` })));

/** Where a part has two of these, the later one wins. */
const looks = HighlightStyle.define([
  { tag: t.heading1, fontWeight: "bold", fontSize: "1.5em" },
  { tag: t.heading2, fontWeight: "bold", fontSize: "1.3em" },
  { tag: t.heading3, fontWeight: "bold", fontSize: "1.15em" },
  { tag: t.heading4, fontWeight: "bold", fontSize: "1.05em" },
  { tag: [t.heading5, t.heading6], fontWeight: "bold" },
  { tag: t.quote, color: "var(--muted)", fontStyle: "italic" },
  { tag: t.strong, fontWeight: "bold" },
  { tag: t.emphasis, fontStyle: "italic" },
  { tag: t.link, color: "var(--accent)", textDecoration: "underline" },
  { tag: inlineCode, color: color("code") },
  ...CODE.map(({ tag, name }) => ({ tag, color: color(name), ...(name === "comment" ? { fontStyle: "italic" } : {}) })),
  { tag: listMark, color: "var(--accent)", fontWeight: "normal", textDecoration: "none" },
  { tag: [t.processingInstruction, address, codeInfo], ...muted },
]);

/** What styles a note in `format`: nothing for plain text. */
export function noteStyle(format: Format): Extension {
  const mono = EditorView.contentAttributes.of({ class: "code" });
  if (format === "markdown") return [mono, markdownText, syntaxHighlighting(looks)];
  if (!isCode(format)) return [];
  // Monospaced whether or not there's a language for it (XML).
  const language = languageNamed(format);
  return language ? [mono, language, syntaxHighlighting(looks)] : mono;
}
