// A document's details beside its pages: its title, author, summary and tags,
// each edited in place. Write a summary has the language model write one. Title, author and summary are bound to the Document, so
// typing goes straight to the database; tags are typed as a list separated by
// commas and saved after a pause, as the Tasks app does.

import { button, db, label, onCleanup, scroll, signal, textArea, textField, vstack, type UiNode } from "@idealos/sdk";
import { fileFacts, tagsOf, tagsTyped } from "./facts.ts";
import { summarizeDocument, summaryFailure } from "./summarize.ts";

/** How wide the details are. */
export const DETAILS_WIDTH = 280;
/** How long typed tags wait before they're saved. */
const SAVE_AFTER_MS = 600;

export interface DetailsProps {
  /** The Document's id. */
  doc: string;
  shown: () => boolean;
  /** The Document's data when the window opened: the tags field starts with its tags. */
  data: Record<string, unknown> | undefined;
  /** A save failed (no permission, say). */
  onError: (message: string) => void;
}

/** A row of the form: a small name over its control. */
const field = (name: string, control: UiNode) =>
  vstack({ gap: 4 }, label({ text: name, size: 12, color: "$muted", weight: "bold" }), control);

export function details(p: DetailsProps): UiNode {
  let timer = -1;
  onCleanup(() => clearTimeout(timer));
  const saveTags = (text: string) => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      db.update(p.doc, { tags: tagsTyped(text) }).catch((e: Error) => p.onError(`The tags couldn't be saved: ${e.message}`));
    }, SAVE_AFTER_MS);
  };
  const [writing, setWriting] = signal(false);
  const [note, setNote] = signal("");
  const writeSummary = () => {
    if (writing()) return;
    setWriting(true);
    setNote("Reading the first pages… (the first time loads the model)");
    summarizeDocument(p.doc).then(
      () => {
        setWriting(false);
        setNote("Written by the language model on this computer. Check it, and edit it as you like.");
      },
      (e: Error & { code?: string }) => {
        setWriting(false);
        setNote(e.code === "no_text" ? "This document has no text to read yet." : summaryFailure(e.code, e.message));
      },
    );
  };
  return scroll(
    { w: DETAILS_WIDTH, gap: 14, padding: 14, class: "sidebar details", hidden: () => !p.shown() },
    label({ text: "Details", weight: "bold", size: 15 }),
    field("Title", textField({ bind: { doc: p.doc, path: "title" }, placeholder: "Untitled document" })),
    field("Author", textField({ bind: { doc: p.doc, path: "author" }, placeholder: "Who wrote it" })),
    field(
      "Summary",
      vstack(
        { gap: 6 },
        textArea({ bind: { doc: p.doc, path: "summary" }, placeholder: "What it's about", h: 140 }),
        button({
          label: () => (writing() ? "Writing…" : "Write a summary"),
          icon: "sparkles",
          class: "flat",
          onClick: writeSummary,
        }),
        label({ text: note, size: 12, color: "$muted", hidden: () => note() === "", max_w: DETAILS_WIDTH - 28 }),
      ),
    ),
    field(
      "Tags",
      textField({
        // What it had when opened; typing is saved after a pause.
        value: tagsOf(p.data).join(", "),
        placeholder: "travel, receipts",
        onChange: saveTags,
      }),
    ),
    vstack({ gap: 4 }, ...fileFacts(p.data).map((text) => label({ text, size: 12, color: "$muted", max_w: DETAILS_WIDTH - 28 }))),
  );
}
