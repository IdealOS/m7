import { SquarePen } from "lucide-react";
import { Button, GridList, GridListItem } from "react-aria-components";
import { tagsOf } from "../../../apps/editor/src/tags.ts";
import { noteSnippet, noteTagLine, noteTitle } from "../../../apps/notes/src/notes.ts";
import { since } from "./hooks.ts";
import type { Doc } from "./sdk-types.ts";

interface Props {
  notes: readonly Doc[];
  selected: string | null;
  onSelect(id: string): void;
  onNew(): void;
  now: number;
}

/** A project's notes, below its to-dos. */
export function ProjectNotes({ notes, selected, onSelect, onNew, now }: Props) {
  return (
    <section className="project-notes" aria-label="Project notes">
      <header>
        <h2>Notes</h2>
        <Button className="icon-button" aria-label="New note" onPress={onNew}>
          <SquarePen size={18} aria-hidden />
        </Button>
      </header>
      <GridList
        aria-label="Notes"
        items={notes}
        dependencies={[now]}
        selectionMode="single"
        selectionBehavior="replace"
        selectedKeys={selected === null ? [] : [selected]}
        onSelectionChange={(s) => {
          const id = s === "all" ? undefined : [...s][0];
          if (typeof id === "string") onSelect(id);
        }}
        renderEmptyState={() => <p className="empty">No notes yet.</p>}
      >
        {(d) => (
          <GridListItem className="note-row" textValue={noteTitle(d)}>
            <span className="note-name">{noteTitle(d)}</span>
            <span className="note-about">
              <span>{since(d.updated, now)}</span> {noteSnippet(d) || "No text"}
            </span>
            {tagsOf(d).length > 0 && <span className="note-about note-row-tags">{noteTagLine(d)}</span>}
          </GridListItem>
        )}
      </GridList>
    </section>
  );
}
