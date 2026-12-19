// Links to documents, the system's own: `doc:<id>` links to a document, and
// `doc:<id>#<place>` to a place in it, in a form its app understands. A PDF's
// place is `page=3&text=Sow%20in%20March`: a page, and text on it to show.
// `opens.open(id, place)` follows one.

/** A `doc:` link's parts: the document and the place in it, if it names one. */
export interface DocLink {
  id: string;
  at?: string;
}

/** A place in a PDF: a page (from 1) and, if any, the text selected there. */
export interface PdfPlace {
  page: number;
  text?: string;
}

/** The longest text a PDF place keeps (the rest is left out of the link). */
export const MAX_PLACE_TEXT = 500;

/** The href of a link to document `id`, at `at` if given. */
export function docHref(id: string, at?: string): string {
  return at ? `doc:${id}#${at}` : `doc:${id}`;
}

/** Where `href` goes, if it's a `doc:` link. */
export function parseDocHref(href: string): DocLink | null {
  const m = /^doc:([0-9A-Za-z][0-9A-Za-z_-]{0,127})(?:#(.*))?$/s.exec(href.trim());
  if (!m) return null;
  return m[2] ? { id: m[1], at: m[2] } : { id: m[1] };
}

/** `text` for a link: percent-encoded, brackets and quotes too, so Markdown and
 * HTML take the link whole. */
function encode(text: string): string {
  return encodeURIComponent(text).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
}

/** A PDF place as a link's fragment: `page=3&text=...`. The text's white space
 * is tidied to single spaces and cut at {@link MAX_PLACE_TEXT} characters. */
export function pdfPlaceText(place: PdfPlace): string {
  const text = tidy(place.text ?? "");
  const cut = Array.from(text).slice(0, MAX_PLACE_TEXT).join("");
  return cut ? `page=${place.page}&text=${encode(cut)}` : `page=${place.page}`;
}

/** The PDF place in a link's fragment, if it names a page. */
export function parsePdfPlace(at: string | undefined): PdfPlace | null {
  if (!at) return null;
  // By hand: app-host's JavaScript has no URLSearchParams.
  const params = new Map<string, string>();
  for (const part of at.split("&")) {
    const eq = part.indexOf("=");
    const key = eq < 0 ? part : part.slice(0, eq);
    try {
      params.set(decodeURIComponent(key), decodeURIComponent(eq < 0 ? "" : part.slice(eq + 1)));
    } catch {
      return null;
    }
  }
  const page = Number(params.get("page"));
  if (!Number.isInteger(page) || page < 1) return null;
  const text = tidy(params.get("text") ?? "");
  return text ? { page, text } : { page };
}

/** White space as single spaces, none at either end. */
export function tidy(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

/** A Markdown link to the text `text` selected on page `page` of PDF `id`,
 * called `title`: `[“text” (Title, page 3)](doc:id#page=3&text=...)`. The link's
 * words are cut at 120 characters; the place keeps more. */
export function pdfMarkdownLink(id: string, title: string, place: PdfPlace): string {
  const words = tidy(place.text ?? "");
  const short = Array.from(words).length > 120 ? `${Array.from(words).slice(0, 119).join("").trimEnd()}…` : words;
  const where = `${tidy(title) || "Document"}, page ${place.page}`;
  const label = short ? `“${short}” (${where})` : where;
  // A ] would end the label early: show it as a ).
  return `[${label.replace(/\]/g, ")").replace(/\[/g, "(")}](${docHref(id, pdfPlaceText(place))})`;
}
