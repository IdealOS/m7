// Settings' sections, and the links that open them: `settings:` and a
// section's name in lower case, words joined by hyphens (`settings:bluetooth`,
// `settings:date-time`), as help pages write them.

export const SECTIONS = [
  "Network",
  "Bluetooth",
  "Printers",
  "Permissions",
  "Display",
  "Desktop",
  "Sound",
  "Input",
  "Date & Time",
  "Language",
  "Location",
  "Mail",
  "Storage",
  "Backup",
  "About",
] as const;
export type Section = (typeof SECTIONS)[number];

/** A section's name in a link: `Date & Time` is `date-time`. */
export function slugOf(section: Section): string {
  return section
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
}

/** The section a `settings:` link opens, if it names one. */
export function sectionFor(url: string): Section | undefined {
  const m = /^settings:([a-z0-9-]+)$/i.exec(url.trim());
  return m ? SECTIONS.find((s) => slugOf(s) === m[1].toLowerCase()) : undefined;
}
