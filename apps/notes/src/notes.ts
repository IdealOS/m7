// What a note is and how a list of them reads, apart from the widgets and the SDK:
// the Mac's Companion app has the same rules from here, so both show the same notes.
//
// A note is a TextDocument, whatever its format, except a file open from a server.

import { FORMATS, isArchived } from "../../editor/src/library.ts";
import type { Format } from "../../editor/src/library.ts";
import { parseTags, tagsOf } from "../../editor/src/tags.ts";
import { link, linkId } from "../../todo/src/todo.ts";
import type { Project } from "../../todo/src/todo.ts";

export const NOTE = "TextDocument";

export { isArchived };

/** The parts of a note that are edited as text. */
export type NoteField = "title" | "body";

/** Anything with a note's fields: a document. */
interface Noted {
  data: Record<string, unknown>;
}

/** A new note, empty, in a project if it's made there. */
export const newNote = (project?: string) => ({
  title: "",
  body: "",
  format: "markdown",
  tags: [],
  ...(project === undefined ? {} : { project: link(project) }),
});

/** The project a note is in, if any. */
export const noteProject = (d: Noted): string | null => linkId(d.data["project"]);

/** What to change to put a note in a project, or in none. */
export const filing = (project: string | null) => ({ project: link(project) });

/** The notes in a project, without the archived ones. */
export const notesIn = <D extends Noted>(notes: readonly D[], project: string): D[] =>
  notes.filter((d) => noteProject(d) === project && !isArchived(d));

export const noteField = (d: Noted, field: NoteField): string => {
  const text = d.data[field];
  return typeof text === "string" ? text : "";
};

export const noteTitle = (d: Noted): string => noteField(d, "title").trim() || "Untitled";

/** What a deleted note is called: the database gives its title, if it has one. */
export const deletedTitle = (d: { title?: string | null }): string => d.title?.trim() || "Untitled";

/** Whether it's a file open from a server, which isn't a note. */
export const isServerFile = (d: Noted): boolean => d.data["remote"] !== undefined;

/** What to change to archive a note, or to take it out of the archive. */
export const archiving = (on: boolean) => ({ archived: on ? true : null });

/** The start of the body, on one line. */
export const noteSnippet = (d: Noted): string => noteField(d, "body").slice(0, 300).replace(/\s+/g, " ").trim();

/** A note's tags on one line, as the list shows them. */
export const noteTagLine = (d: Noted): string =>
  tagsOf(d)
    .map((t) => `#${t}`)
    .join(" ");

/** A note's project and tags on one line, as the list shows them. */
export function noteAboutLine(d: Noted, projects: readonly Project[]): string {
  const project = projects.find((p) => p.id === noteProject(d));
  return [project ? project.title || "New project" : "", noteTagLine(d)].filter((t) => t !== "").join(" · ");
}

/** The notes with every word of `query` in the title, body or tags, in any case. */
export function findNotes<D extends Noted>(notes: readonly D[], query: string): readonly D[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return notes;
  return notes.filter((d) => {
    const tags = tagsOf(d).map((t) => `#${t}`);
    const text = [noteField(d, "title"), noteField(d, "body"), ...tags].join("\n").toLowerCase();
    return words.every((w) => text.includes(w));
  });
}

/** The formats to choose from for a note in `format`: Markdown or plain text, or
 * what it is already. */
export const noteFormats = (format: Format): readonly (readonly [Format, string])[] =>
  FORMATS.filter(([id]) => id === "markdown" || id === "plain" || id === format);

/** `d`'s tags with some added and some taken off. */
export function changedTags(d: Noted, { add = [], remove = [] }: { add?: readonly string[]; remove?: readonly string[] }): string[] {
  const lower = (tags: readonly string[]) => tags.map((t) => t.toLowerCase());
  const gone = lower(remove);
  return [...new Set([...tagsOf(d).filter((t) => !gone.includes(t)), ...lower(add)])];
}

/** What's typed in the field for adding tags: a comma ends a tag, so the tags to
 * add now, and what's left in the field. */
export function typedTags(text: string): { add: string[]; left: string } {
  const end = text.lastIndexOf(",");
  if (end < 0) return { add: [], left: text.trimStart() };
  return { add: parseTags(text.slice(0, end)), left: text.slice(end + 1).trimStart() };
}

/** The tags of `known` to suggest as `typed` is typed, for a note that has `tags`. */
export function suggestedTags(known: readonly string[], tags: readonly string[], typed: string, most = 4): string[] {
  const text = typed.trim().toLowerCase();
  if (text === "") return [];
  return known.filter((t) => t !== text && !tags.includes(t) && t.toLowerCase().includes(text)).slice(0, most);
}
