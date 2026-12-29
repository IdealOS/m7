import { ChevronDown, ChevronLeft, Search, SquarePen, Trash2, X } from "lucide-react";
import { useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import type { ReactNode, RefObject } from "react";
import {
  Button,
  Dialog,
  DialogTrigger,
  GridList,
  GridListItem,
  Heading,
  Input,
  ListBox,
  ListBoxItem,
  Modal,
  Popover,
  SearchField,
  Select,
  SelectValue,
  TextField,
} from "react-aria-components";
import type { Selection } from "react-aria-components";
import { formatOf } from "../../../apps/editor/src/library.ts";
import type { Format } from "../../../apps/editor/src/library.ts";
import { allTags, tagsOf } from "../../../apps/editor/src/tags.ts";
import { findNotes, noteFormats, noteSnippet, noteTagLine, noteTitle } from "../../../apps/notes/src/notes.ts";
import type { NoteField } from "../../../apps/notes/src/notes.ts";
import { since } from "./hooks.ts";
import { NoteBody } from "./NoteBody.tsx";
import { NoteTags } from "./NoteTags.tsx";
import type { NoteText } from "./noteText.ts";
import type { NoteStore, NotesState } from "./noteStore.ts";

interface Props extends NotesState {
  selected: string | null;
  onSelect(id: string | null): void;
  now: number;
  text(id: string, field: NoteField): NoteText;
  create(): Promise<string | null>;
  tag: NoteStore["tag"];
  setFormat: NoteStore["setFormat"];
  remove(id: string): Promise<void>;
  clearError(): void;
  /** On a phone, where a note covers the list: goes back from the list to the lists. */
  onLists?: () => void;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** The notes: a list to search, and the selected one to edit. */
export function Notes(p: Props) {
  const [query, setQuery] = useState("");
  // A note just made is ready for its title.
  const [made, setMade] = useState<string | null>(null);
  const tags = allTags(p.notes);
  const [picked, setPicked] = useState<string | null>(null);
  // Every note, once none has the tag any more.
  const tag = picked !== null && tags.includes(picked) ? picked : null;
  const found = findNotes(tag === null ? p.notes : p.notes.filter((d) => tagsOf(d).includes(tag)), query);
  const note = p.notes.find((d) => d.id === p.selected);
  const select = (s: Selection) => {
    const id = s === "all" ? undefined : [...s][0];
    if (typeof id === "string") p.onSelect(id);
  };
  const create = async () => {
    const id = await p.create();
    if (id === null) return;
    setQuery("");
    setPicked(null);
    setMade(id);
    p.onSelect(id);
  };
  // On a phone the note covers all this.
  const covered = p.onLists !== undefined && note !== undefined;
  return (
    <main className="main">
      {p.onLists && (
        <Button className="back-button" onPress={p.onLists} isDisabled={covered}>
          <ChevronLeft size={22} aria-hidden /> Lists
        </Button>
      )}
      {p.error && (
        <p className="error" role="alert">
          {p.error} <Button onPress={p.clearError}>Dismiss</Button>
        </p>
      )}
      <div className="notes">
        <section className="notes-side" aria-label="All notes" inert={covered}>
          <header className="notes-header">
            <h1>Notes</h1>
            <Button className="icon-button" aria-label="New note" onPress={() => void create()}>
              <SquarePen size={18} aria-hidden />
            </Button>
          </header>
          <SearchField className="notes-search" aria-label="Search notes" value={query} onChange={setQuery}>
            <Search size={14} aria-hidden />
            <Input placeholder="Search" />
            <Button className="icon-button" aria-label="Clear search">
              <X size={14} aria-hidden />
            </Button>
          </SearchField>
          {tags.length > 0 && <TagFilter tags={tags} tag={tag} onPick={setPicked} />}
          {p.loaded && (
            <GridList
              className="notes-list"
              aria-label="Notes"
              items={found}
              dependencies={[p.now]}
              selectionMode="single"
              selectionBehavior="replace"
              disallowEmptySelection
              selectedKeys={note ? [note.id] : []}
              onSelectionChange={select}
              renderEmptyState={() => (
                <p className="empty">{query.trim() || tag ? "No notes found." : "No notes yet."}</p>
              )}
            >
              {(d) => (
                <GridListItem className="note-row" textValue={noteTitle(d)}>
                  <span className="note-name">{noteTitle(d)}</span>
                  <span className="note-about">
                    <span>{since(d.updated, p.now)}</span> {noteSnippet(d) || "No text"}
                  </span>
                  {tagsOf(d).length > 0 && <span className="note-about note-row-tags">{noteTagLine(d)}</span>}
                </GridListItem>
              )}
            </GridList>
          )}
        </section>
        {note ? (
          <NoteEditor
            key={note.id}
            title={p.text(note.id, "title")}
            body={p.text(note.id, "body")}
            name={noteTitle(note)}
            isNew={note.id === made}
            format={formatOf(note)}
            onFormat={(format) => void p.setFormat(note.id, format)}
            tags={
              <NoteTags
                tags={tagsOf(note)}
                known={tags}
                onAdd={(add) => p.tag(note.id, { add })}
                onRemove={(remove) => void p.tag(note.id, { remove })}
              />
            }
            onBack={p.onLists && (() => p.onSelect(null))}
            onDelete={() => {
              p.onSelect(null);
              void p.remove(note.id);
            }}
          />
        ) : (
          <p className="note-none">{p.loaded ? "No note selected" : ""}</p>
        )}
      </div>
      {p.children}
    </main>
  );
}

interface TagFilterProps {
  tags: readonly string[];
  tag: string | null;
  onPick(tag: string | null): void;
}

/** Picks a tag, to list only the notes that have it. */
function TagFilter({ tags, tag, onPick }: TagFilterProps) {
  // Keys can't be mistaken for a tag called the same.
  const items = [{ id: "all", name: "Any tag" }, ...tags.map((t) => ({ id: `#${t}`, name: t }))];
  return (
    <Select
      aria-label="Show tag"
      className="tag-filter"
      selectedKey={tag === null ? "all" : `#${tag}`}
      onSelectionChange={(id) => onPick(id === null || id === "all" ? null : String(id).slice(1))}
    >
      <Button className="select-button">
        <SelectValue /> <ChevronDown size={14} aria-hidden />
      </Button>
      <Popover>
        <ListBox className="select-list" items={items}>
          {({ name }) => <ListBoxItem>{name}</ListBoxItem>}
        </ListBox>
      </Popover>
    </Select>
  );
}

interface FormatProps {
  format: Format;
  onFormat(format: Format): void;
}

/** What a note is written in: Markdown or plain text, or what it is already. */
function FormatChoice({ format, onFormat }: FormatProps) {
  const formats = noteFormats(format);
  return (
    <Select
      aria-label="Format"
      selectedKey={format}
      onSelectionChange={(id) => {
        const chosen = formats.find(([f]) => f === id)?.[0];
        if (chosen && chosen !== format) onFormat(chosen);
      }}
    >
      <Button className="select-button note-format">
        <SelectValue /> <ChevronDown size={14} aria-hidden />
      </Button>
      <Popover>
        <ListBox className="select-list">
          {formats.map(([id, name]) => (
            <ListBoxItem key={id} id={id}>
              {name}
            </ListBoxItem>
          ))}
        </ListBox>
      </Popover>
    </Select>
  );
}

interface EditorProps extends FormatProps {
  title: NoteText;
  body: NoteText;
  name: string;
  isNew: boolean;
  /** The note's tags, to change. */
  tags: ReactNode;
  /** On a phone, goes back to the list this covers. */
  onBack?: () => void;
  onDelete(): void;
}

function NoteEditor({ title, body, name, isNew, tags, format, onFormat, onBack, onDelete }: EditorProps) {
  const [titleRef, titleProps] = useNoteText(title);
  return (
    <section className="note" aria-label="Note">
      {onBack && (
        <Button className="back-button" onPress={onBack}>
          <ChevronLeft size={22} aria-hidden /> Notes
        </Button>
      )}
      <header className="note-header">
        <TextField
          aria-label="Title"
          className="note-title"
          autoFocus={isNew}
          value={titleProps.value}
          onChange={title.typed}
        >
          <Input ref={titleRef} className="title-input" placeholder="Title" {...titleProps.composition} />
        </TextField>
        <FormatChoice format={format} onFormat={onFormat} />
        <DialogTrigger>
          <Button className="icon-button" aria-label="Delete note">
            <Trash2 size={16} aria-hidden />
          </Button>
          <Modal className="modal" isDismissable>
            <Dialog className="dialog" role="alertdialog">
              {({ close }) => (
                <>
                  <Heading slot="title">Delete “{name}”?</Heading>
                  <p className="muted">It's deleted from your other devices too.</p>
                  <div className="dialog-buttons">
                    <Button onPress={close}>Cancel</Button>
                    <Button
                      className="delete-button"
                      onPress={() => {
                        close();
                        onDelete();
                      }}
                    >
                      Delete
                    </Button>
                  </div>
                </>
              )}
            </Dialog>
          </Modal>
        </DialogTrigger>
      </header>
      {tags}
      <NoteBody text={body} format={format} />
    </section>
  );
}

interface FieldProps {
  value: string;
  composition: { onCompositionStart(): void; onCompositionEnd(): void };
}

/** A field showing `text`, whose selection keeps its place when a change syncs in. */
function useNoteText(text: NoteText): [RefObject<HTMLInputElement | null>, FieldProps] {
  const ref = useRef<HTMLInputElement>(null);
  const shown = useSyncExternalStore(text.subscribe, text.shown);
  useLayoutEffect(
    () =>
      text.watchSelection(() => {
        const el = ref.current;
        return el && document.activeElement === el ? [el.selectionStart ?? 0, el.selectionEnd ?? 0] : null;
      }),
    [text],
  );
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || !shown.selection || document.activeElement !== el) return;
    el.setSelectionRange(...shown.selection);
  }, [shown]);
  return [
    ref,
    {
      value: shown.value,
      composition: {
        onCompositionStart: () => text.composing(true),
        // The composed text itself may come just after this event.
        onCompositionEnd: () => setTimeout(() => text.composing(false)),
      },
    },
  ];
}
