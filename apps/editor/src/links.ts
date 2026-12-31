// Links in a note's preview.

import { parseDocHref, type DocLink } from "../../../sdk/src/links.ts";

/** Where `href` goes if it's a link to another document: its id, and the
 * place in it (`doc:<id>#page=3&text=...`, a PDF's page and text) if it names one. */
export function docTarget(href: string): DocLink | null {
  const link = parseDocHref(href);
  return link && /^[0-9a-f-]{36}$/.test(link.id) ? link : null;
}

/** How to follow a link to document `link`: in the Editor if it's one of
 * `notes` (its own documents) and names no place, else in the document's app. */
export function followIn(link: DocLink, notes: ReadonlySet<string>): "editor" | "app" {
  return notes.has(link.id) && !link.at ? "editor" : "app";
}

/** Whether `href` is an address that another app opens: a web page, or an email address. */
export const isWebAddress = (href: string): boolean => /^(https?:\/\/|mailto:)/i.test(href);
