// A note's tags, apart from the SDK so the Mac's Companion app has the same rules.

/** Anything with tags: a document. */
interface Tagged {
  data: Record<string, unknown>;
}

/** A document's tags, each once: one added on two devices at the same time is
 * there twice. */
export function tagsOf(d: Tagged): string[] {
  const tags = d.data.tags;
  return Array.isArray(tags) ? [...new Set(tags.filter((t): t is string => typeof t === "string" && t !== ""))] : [];
}

/** Every tag any of `docs` has, sorted. */
export function allTags(docs: readonly Tagged[]): string[] {
  return [...new Set(docs.flatMap(tagsOf))].sort((a, b) => a.localeCompare(b));
}

/** Tags typed as a list separated by commas: trimmed, without blanks or repeats. */
export function parseTags(text: string): string[] {
  return [...new Set(text.split(",").map((t) => t.trim()).filter((t) => t !== ""))];
}

/** `now` with the change someone made to `from` to get `to`: what they added and
 * took out, and nothing else, so a tag that synced in meanwhile stays. */
export function retagged(now: readonly string[], from: readonly string[], to: readonly string[]): string[] {
  if (sameTags(now, from)) return [...to];
  const added = to.filter((t) => !from.includes(t));
  return [...new Set([...now.filter((t) => to.includes(t) || !from.includes(t)), ...added])];
}

export const sameTags = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((t, i) => t === b[i]);
