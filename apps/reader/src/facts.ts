// What the Details show about a Document, apart from the UI so it can be tested.

import { countText } from "../../../sdk/src/count.ts";

/** Tags typed as a list separated by commas: trimmed, without a leading `#`,
 * blanks or repeats (case aside: the first spelling stays). */
export function tagsTyped(text: string): string[] {
  const out: string[] = [];
  for (const raw of text.split(",")) {
    const t = raw.trim().replace(/^#+/, "").trim();
    if (t && !out.some((o) => o.toLowerCase() === t.toLowerCase())) out.push(t);
  }
  return out;
}

/** A Document's tags: the strings of its `tags` list, each once (one added on two
 * devices at the same time is there twice). */
export function tagsOf(data: Record<string, unknown> | undefined): string[] {
  const tags = data?.tags;
  return Array.isArray(tags) ? [...new Set(tags.filter((t): t is string => typeof t === "string" && t.trim() !== ""))] : [];
}

/** What the file says about itself that isn't edited here: its page count,
 * and its subject and keywords if it gives them. */
export function fileFacts(data: Record<string, unknown> | undefined): string[] {
  const facts: string[] = [];
  const pages = data?.pages;
  if (typeof pages === "number" && pages > 0) facts.push(countText(pages, "page", "pages"));
  for (const [key, name] of [["subject", "Subject"], ["keywords", "Keywords"]] as const) {
    const v = data?.[key];
    if (typeof v === "string" && v.trim()) facts.push(`${name}: ${v.trim()}`);
  }
  return facts;
}
