// Settings' sections, and the links that open them: `settings:` and a
// section's name in lower case, words joined by hyphens (`settings:bluetooth`,
// `settings:date-time`), as help pages write them.

export const SECTIONS = [
  "Network",
  "Bluetooth",
  "Printers",
  "Apps",
  "Permissions",
  "Display",
  "Desktop",
  "Colours",
  "Sound",
  "Mouse",
  "Keyboard",
  "Date & Time",
  "Language",
  "Location",
  "Web",
  "Mail",
  "Chat",
  "Storage",
  "Backup",
  "Servers",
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
  const slug = m?.[1].toLowerCase();
  // What Keyboard and Mouse were as one, and Chat when it was only a Mac's messages.
  const old: Record<string, Section> = { input: "Keyboard", messages: "Chat" };
  return (slug && old[slug]) || SECTIONS.find((s) => slugOf(s) === slug);
}
