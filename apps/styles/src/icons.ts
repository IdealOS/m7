// The icons to choose from, in the order the picker shows them.

/** What suits something that opens and closes, shown before the rest. */
const LIKELY = [
  "chevron-right", "chevron-down", "chevrons-right", "chevrons-down", "arrow-right", "arrow-down", "circle-chevron-right", "circle-chevron-down",
  "plus", "minus", "circle-plus", "circle-minus", "square-plus", "square-minus", "folder", "folder-open",
];

/** The icons whose names have every word of `find`, the likely ones first while
 * it's empty. */
export function iconsFor(all: readonly string[], find: string): string[] {
  const words = find.toLowerCase().split(/[\s-]+/).filter((w) => w !== "");
  if (words.length > 0) return all.filter((name) => words.every((w) => name.includes(w)));
  const likely = LIKELY.filter((name) => all.includes(name));
  return [...likely, ...all.filter((name) => !likely.includes(name))];
}
