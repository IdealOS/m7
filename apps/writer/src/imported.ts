// What a document made from a Word file says of the file: what of it isn't here. importd
// keeps it as the document's `imported`, until it's been read.

import { countText } from "../../../sdk/src/count.ts";

/** What each kind of thing left out is called, one and many. */
const THINGS: Readonly<Record<string, readonly [string, string]>> = {
  picture: ["picture", "pictures"],
  shape: ["shape", "shapes"],
  chart: ["chart", "charts"],
  diagram: ["diagram", "diagrams"],
  equation: ["equation", "equations"],
  object: ["embedded file", "embedded files"],
  symbol: ["symbol", "symbols"],
  footnote: ["footnote", "footnotes"],
  endnote: ["endnote", "endnotes"],
  comment: ["comment", "comments"],
  header: ["header or footer", "headers and footers"],
  placed: ["thing placed on the page", "things placed on the page"],
};
/** What's here, and unlike it is in the file. */
const CHANGED: Readonly<Record<string, string>> = {
  table: "Tables too big for Writer are plain text.",
  columns: "Text in columns is in one.",
  numbering: "Some lists are numbered another way.",
  raised: "Superscripts and subscripts are ordinary text.",
};
/** How many fonts are named. */
const MOST = 3;

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const list = (all: readonly string[]) => (all.length < 2 ? all.join("") : `${all.slice(0, -1).join(", ")} and ${all.at(-1)}`);

/** What was left out, by name, of `left`: how many of each kind. */
function goneFrom(left: Record<string, unknown>): string[] {
  return Object.entries(THINGS).flatMap(([k, [one, many]]) => {
    const n = left[k];
    return typeof n === "number" && n > 0 ? [countText(n, one, many)] : [];
  });
}

/** What to say once `title` is saved as a Word file, without `left`. */
export function savedText(title: string, left: Record<string, unknown>): string {
  const gone = goneFrom(left);
  return `“${title}” is a Word file in the database now${gone.length > 0 ? `, without ${list(gone)}` : ""}.`;
}

/** What to say about a document's `imported`. "" if there's nothing. */
export function importedText(v: unknown): string {
  if (!isObject(v)) return "";
  const left = isObject(v.leftOut) ? v.leftOut : {};
  const count = (k: string) => (typeof left[k] === "number" && left[k] > 0 ? left[k] : 0);
  const gone = goneFrom(left);
  // How much hidden text there is means nothing to anyone.
  if (count("hidden") > 0) gone.push("hidden text");
  const fonts = Object.entries(isObject(v.fonts) ? v.fonts : {}).filter((f): f is [string, string] => typeof f[1] === "string");
  const [named, more] = [fonts.slice(0, MOST), fonts.length - MOST];
  return [
    ...(gone.length > 0 ? [`Left out of this copy: ${list(gone)}.`] : []),
    ...Object.entries(CHANGED).flatMap(([k, text]) => (count(k) > 0 ? [text] : [])),
    ...(named.length > 0 ? [`${list(named.map(([from, to]) => `${from} is shown as ${to}`))}${more > 0 ? `, and ${countText(more, "other font", "other fonts")} changed too` : ""}.`] : []),
  ].join(" ");
}
