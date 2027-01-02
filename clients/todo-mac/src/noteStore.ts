// The notes: what the window shows of them, and their changes on the way to the
// database. Calls to the database go one at a time, in order, so an answer never
// tells of an older state than the one before it.

import { useEffect, useState, useSyncExternalStore } from "react";
import type { Format } from "../../../apps/editor/src/library.ts";
import { archiving, changedTags, filing, newNote, NOTE, noteField } from "../../../apps/notes/src/notes.ts";
import type { NoteField } from "../../../apps/notes/src/notes.ts";
import type { Backend, DeletedNote, Patch } from "./backend.ts";
import { errorText } from "./hooks.ts";
import { noteText } from "./noteText.ts";
import type { NoteText } from "./noteText.ts";
import type { Doc } from "./sdk-types.ts";

export interface NotesState {
  /** False on an iPhone, which has to-dos only for now. */
  available: boolean;
  loaded: boolean;
  /** The most recently changed first. */
  notes: readonly Doc[];
  /** Those deleted, which can be brought back, the latest first. */
  deleted: readonly DeletedNote[];
  error: string | null;
}

export interface NoteStore {
  state(): NotesState;
  subscribe(f: () => void): () => void;
  /** Load the notes, and again when sync brings changes in, until the function it returns is called. */
  start(): () => void;
  /** A note's title or body, to edit. */
  text(id: string, field: NoteField): NoteText;
  /** A new, empty note's id, or null if it couldn't be made. It goes in `project`, if given. */
  create(project?: string): Promise<string | null>;
  /** Add and take off tags. Resolves to whether that was saved. */
  tag(id: string, change: { add?: readonly string[]; remove?: readonly string[] }): Promise<boolean>;
  setFormat(id: string, format: Format): Promise<boolean>;
  /** Put a note in a project, or in none. */
  setProject(id: string, project: string | null): Promise<boolean>;
  /** Put a note in the archive, or take it out. */
  archive(id: string, on: boolean): Promise<boolean>;
  /** Resolves to whether it was deleted. */
  remove(id: string): Promise<boolean>;
  /** Resolves to whether the note is back. */
  bringBack(id: string): Promise<boolean>;
  clearError(): void;
}

const newestFirst = (docs: readonly Doc[]) =>
  [...docs].sort((a, b) => b.updated - a.updated || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0));

export function noteStore(backend: Backend): NoteStore {
  let state: NotesState = { available: false, loaded: false, notes: [], deleted: [], error: null };
  const watchers = new Set<() => void>();
  const set = (patch: Partial<NotesState>) => {
    state = { ...state, ...patch };
    for (const f of watchers) f();
  };
  /** The texts that have been opened, by note. */
  const texts = new Map<string, Map<NoteField, NoteText>>();

  let last: Promise<unknown> = Promise.resolve();
  /** `f` once every call before it has been answered; null if it fails. */
  const inTurn = <T>(f: () => Promise<T>): Promise<T | null> => {
    const mine = last.then(f).catch((e: unknown) => {
      set({ error: errorText(e) });
      return null;
    });
    last = mine;
    return mine;
  };

  const arrived = (d: Doc) => {
    for (const [field, text] of texts.get(d.id) ?? []) text.arrived(noteField(d, field));
  };
  const load = async () => {
    const [found, deleted] = [await backend.notes(), await backend.deletedNotes()];
    const notes = newestFirst(found);
    const ids = new Set(notes.map((d) => d.id));
    for (const id of texts.keys()) if (!ids.has(id)) texts.delete(id);
    notes.forEach(arrived);
    set({ loaded: true, notes, deleted });
  };
  const reload = () =>
    inTurn(async () => {
      if (!state.available) {
        if (!(await backend.types()).includes(NOTE)) return;
        set({ available: true });
      }
      await load();
    });

  /** Send the next change to a text, and then any more. */
  const send = (id: string, field: NoteField, text: NoteText) =>
    inTurn(async () => {
      const edit = text.unsent();
      // Nothing to send, or the note has been deleted.
      if (!edit || texts.get(id)?.get(field) !== text) return;
      try {
        const { applied, doc } = await backend.splice({ id, field, ...edit });
        if (applied) text.sent(noteField(doc, field));
        // Not applied: sync changed the text first. This merges that in, and the
        // edit is worked out again.
        arrived(doc);
        set({ notes: newestFirst(state.notes.map((d) => (d.id === id ? doc : d))) });
        if (text.unsent()) void send(id, field, text);
      } catch (e) {
        await load();
        throw e;
      }
    });

  /** Change a note's fields, worked out from the note as the database has it now. */
  const update = async (id: string, patch: (d: Doc) => Patch) => {
    const done = await inTurn(async () => {
      const doc = await backend.libraryDoc(id);
      if (!doc) throw new Error("That note isn't here any more.");
      await backend.update(id, patch(doc));
      await load();
      return true;
    });
    return done === true;
  };

  /** Delete a note, or bring it back, and load what there is then. */
  const gone = async (id: string, change: (id: string) => Promise<unknown>) => {
    const done = await inTurn(async () => {
      await change(id);
      await load();
      return true;
    });
    return done === true;
  };

  return {
    state: () => state,
    subscribe: (f) => {
      watchers.add(f);
      return () => void watchers.delete(f);
    },
    start: () => {
      void reload();
      return backend.onDocsChanged(() => void reload());
    },
    text: (id, field) => {
      const ofNote = texts.get(id) ?? new Map<NoteField, NoteText>();
      texts.set(id, ofNote);
      const open = ofNote.get(field);
      if (open) return open;
      const doc = state.notes.find((d) => d.id === id);
      const text: NoteText = noteText(doc ? noteField(doc, field) : "", () => void send(id, field, text));
      ofNote.set(field, text);
      return text;
    },
    create: (project) =>
      inTurn(async () => {
        const doc = await backend.create(NOTE, newNote(project));
        await load();
        return doc.id;
      }),
    tag: (id, change) => update(id, (d) => ({ tags: changedTags(d, change) })),
    setFormat: (id, format) => update(id, () => ({ format })),
    setProject: (id, project) => update(id, () => filing(project)),
    archive: (id, on) => update(id, () => archiving(on)),
    remove: (id) => gone(id, (i) => backend.remove(i)),
    bringBack: (id) => gone(id, (i) => backend.bringBack(i)),
    clearError: () => set({ error: null }),
  };
}

/** The notes in `backend`, kept up to date, and what changes them. */
export function useNotes(backend: Backend): NotesState & Omit<NoteStore, "state" | "subscribe" | "start"> {
  const [store] = useState(() => noteStore(backend));
  useEffect(() => store.start(), [store]);
  const state = useSyncExternalStore(store.subscribe, store.state);
  const { text, create, tag, setFormat, setProject, archive, remove, bringBack, clearError } = store;
  return { ...state, text, create, tag, setFormat, setProject, archive, remove, bringBack, clearError };
}
