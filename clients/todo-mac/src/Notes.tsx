import { Search, SquarePen, Trash2, X } from "lucide-react";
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
  Modal,
  SearchField,
  TextArea,
  TextField,
} from "react-aria-components";
import type { Selection } from "react-aria-components";
import { since } from "./hooks.ts";
import type { NoteText } from "./noteText.ts";
import { findNotes, noteSnippet, noteTitle } from "./noteStore.ts";
import type { NoteField, NotesState } from "./noteStore.ts";

interface Props extends NotesState {
  selected: string | null;
  onSelect(id: string | null): void;
  now: number;
  text(id: string, field: NoteField): NoteText;
  create(): Promise<string | null>;
  remove(id: string): Promise<void>;
  clearError(): void;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** The notes: a list to search, and the selected one to edit. */
export function Notes(p: Props) {
  const [query, setQuery] = useState("");
  // A note just made is ready for its title.
  const [made, setMade] = useState<string | null>(null);
  const found = findNotes(p.notes, query);
  const note = p.notes.find((d) => d.id === p.selected);
  const select = (s: Selection) => {
    const id = s === "all" ? undefined : [...s][0];
    if (typeof id === "string") p.onSelect(id);
  };
  const create = async () => {
    const id = await p.create();
    if (id === null) return;
    setQuery("");
    setMade(id);
    p.onSelect(id);
  };
  return (
    <main className="main">
      {p.error && (
        <p className="error" role="alert">
          {p.error} <Button onPress={p.clearError}>Dismiss</Button>
        </p>
      )}
      <div className="notes">
        <section className="notes-side" aria-label="All notes">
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
              renderEmptyState={() => <p className="empty">{query.trim() ? "No notes found." : "No notes yet."}</p>}
            >
              {(d) => (
                <GridListItem className="note-row" textValue={noteTitle(d)}>
                  <span className="note-name">{noteTitle(d)}</span>
                  <span className="note-about">
                    <span>{since(d.updated, p.now)}</span> {noteSnippet(d) || "No text"}
                  </span>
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

interface EditorProps {
  title: NoteText;
  body: NoteText;
  name: string;
  isNew: boolean;
  onDelete(): void;
}

function NoteEditor({ title, body, name, isNew, onDelete }: EditorProps) {
  const [titleRef, titleProps] = useNoteText<HTMLInputElement>(title);
  const [bodyRef, bodyProps] = useNoteText<HTMLTextAreaElement>(body);
  return (
    <section className="note" aria-label="Note">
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
      <TextField aria-label="Text" className="note-body" value={bodyProps.value} onChange={body.typed}>
        <TextArea ref={bodyRef} placeholder="Write something" {...bodyProps.composition} />
      </TextField>
    </section>
  );
}

interface FieldProps {
  value: string;
  composition: { onCompositionStart(): void; onCompositionEnd(): void };
}

/** A field showing `text`, whose selection keeps its place when a change syncs in. */
function useNoteText<E extends HTMLInputElement | HTMLTextAreaElement>(
  text: NoteText,
): [RefObject<E | null>, FieldProps] {
  const ref = useRef<E>(null);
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
    const { scrollTop } = el;
    el.setSelectionRange(...shown.selection);
    el.scrollTop = scrollTop;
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
