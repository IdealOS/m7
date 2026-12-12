// Links in a note's preview.

/** Where `href` goes if it's a link to another document: its id. */
export function docTarget(href: string): string | null {
  return /^doc:([0-9a-f-]{36})$/.exec(href)?.[1] ?? null;
}
