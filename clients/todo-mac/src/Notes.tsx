import { Archive, ArchiveRestore, ChevronDown, ChevronLeft, Eye, Search, SquarePen, Trash2, X } from "lucide-react";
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
  ToggleButton,
  ToggleButtonGroup,
} from "react-aria-components";
import type { Selection } from "react-aria-components";
import type { Project } from "../../../apps/todo/src/todo.ts";
import { formatOf, isArchived, nextAfter } from "../../../apps/editor/src/library.ts";
import type { Format } from "../../../apps/editor/src/library.ts";
import { allTags, tagsOf } from "../../../apps/editor/src/tags.ts";
import {
  deletedTitle,
  findNotes,
  noteFormats,
  noteProject,
  noteSnippet,
  noteTagLine,
  noteTitle,
} from "../../../apps/notes/src/notes.ts";
import type { NoteField } from "../../../apps/notes/src/notes.ts";
import { useCommand } from "./commands.ts";
import type { DeletedNote } from "./backend.ts";
import { since } from "./hooks.ts";
import { NoteBody } from "./NoteBody.tsx";
import { NotePreview } from "./NotePreview.tsx";
import type { Follow } from "./NotePreview.tsx";
import { NoteTags } from "./NoteTags.tsx";
import type { NoteText } from "./noteText.ts";
import type { NoteStore, NotesState } from "./noteStore.ts";
import { ProjectChoice } from "./ProjectChoice.tsx";
import { PanelToggle } from "./PanelToggle.tsx";
import type { Doc } from "./sdk-types.ts";
import { useCollapsed } from "./stored.ts";
import { TagFilter } from "./TagFilter.tsx";

interface Props extends NotesState {
  selected: string | null;
  onSelect(id: string | null): void;
  now: number;
  text(id: string, field: NoteField): NoteText;
  create(): Promise<string | null>;
  tag: NoteStore["tag"];
  setFormat: NoteStore["setFormat"];
  setProject: NoteStore["setProject"];
  projects: readonly Project[];
  archive: NoteStore["archive"];
  remove: NoteStore["remove"];
  bringBack: NoteStore["bringBack"];
  clearError(): void;
  /** What a note's links and pictures need, to show it as it reads. */
  follow: Follow;
  /** Why a link wasn't followed. */
  problem: string | null;
  onProblemSeen(): void;
  /** On a phone, where a note covers the list: goes back from the list to the lists. */
  onLists?: () => void;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** The lists of notes there are. */
const PLACES = [
  ["notes", "Notes"],
  ["archive", "Archived"],
  ["deleted", "Deleted"],
] as const;
type Place = (typeof PLACES)[number][0];

/** What was just done, and what takes it back. */
interface Done {
  text: string;
  undo(): Promise<boolean>;
}

/** The notes: a list to search, and the selected one to edit. */
export function Notes(p: Props) {
  const [query, setQuery] = useState("");
  // A note just made is ready for its title.
  const [made, setMade] = useState<string | null>(null);
  const [place, setPlace] = useState<Place>("notes");
  const [done, setDone] = useState<Done | null>(null);
  // Notes are shown as they read, one after another, until the user wants to write.
  const [previewing, setPreviewing] = useState(false);
  const [narrow, setNarrow] = useCollapsed("notes");
  const collapsed = narrow && !p.onLists;
  const listed = p.notes.filter((d) => isArchived(d) === (place === "archive"));
  const tags = allTags(listed);
  const [picked, setPicked] = useState<string | null>(null);
  // Every note, once none has the tag any more.
  const tag = picked !== null && tags.includes(picked) ? picked : null;
  const found = findNotes(tag === null ? listed : listed.filter((d) => tagsOf(d).includes(tag)), query);
  const note = p.notes.find((d) => d.id === p.selected);
  const select = (s: Selection) => {
    const id = s === "all" ? undefined : [...s][0];
    if (typeof id === "string") p.onSelect(id);
  };
  const create = async () => {
    const id = await p.create();
    if (id === null) return;
    setPlace("notes");
    setQuery("");
    setPicked(null);
    setMade(id);
    setPreviewing(false);
    p.onSelect(id);
  };
  useCommand(!p.onLists, { key: "n" }, () => void create());
  const go = (to: Place) => {
    setPlace(to);
    setQuery("");
    setPicked(null);
    p.onSelect(null);
  };
  /** Close a note: for the one after it in the list, or on a phone for the list. */
  const leave = (id: string) => p.onSelect(p.onLists ? null : nextAfter(found, id));
  const archive = async (d: Doc) => {
    const on = !isArchived(d);
    leave(d.id);
    if (!(await p.archive(d.id, on))) return;
    const name = noteTitle(d);
    setDone({
      text: on ? `Archived “${name}”.` : `“${name}” is out of the archive.`,
      undo: () => p.archive(d.id, !on),
    });
  };
  const remove = async (d: Doc) => {
    leave(d.id);
    if (await p.remove(d.id)) setDone({ text: `Deleted “${noteTitle(d)}”.`, undo: () => p.bringBack(d.id) });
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
      {p.problem && (
        <p className="error" role="alert">
          {p.problem} <Button onPress={p.onProblemSeen}>Dismiss</Button>
        </p>
      )}
      {done && (
        <p className="note-done" role="status">
          <span>{done.text}</span>
          <Button
            onPress={() => {
              setDone(null);
              void done.undo();
            }}
          >
            Undo
          </Button>
          <Button className="icon-button" aria-label="Dismiss" onPress={() => setDone(null)}>
            <X size={14} aria-hidden />
          </Button>
        </p>
      )}
      <div className="notes">
        <section className={collapsed ? "notes-side collapsed" : "notes-side"} aria-label="All notes" inert={covered}>
          <header className="notes-header">
            <h1>Notes</h1>
            {!p.onLists && (
              <PanelToggle name="the list of notes" side="left" collapsed={collapsed} onCollapse={setNarrow} />
            )}
            <Button className="icon-button" aria-label="New note" onPress={() => void create()}>
              <SquarePen size={18} aria-hidden />
            </Button>
          </header>
          <ToggleButtonGroup
            className="note-places"
            aria-label="Show"
            selectionMode="single"
            disallowEmptySelection
            selectedKeys={[place]}
            onSelectionChange={(keys) => {
              const to = PLACES.find(([id]) => keys.has(id))?.[0];
              if (to && to !== place) go(to);
            }}
          >
            {PLACES.map(([id, name]) => (
              <ToggleButton key={id} id={id}>
                {name}
              </ToggleButton>
            ))}
          </ToggleButtonGroup>
          {place === "deleted" && p.loaded && (
            <DeletedNotes notes={p.deleted} now={p.now} onBringBack={(id) => void p.bringBack(id)} />
          )}
          {place !== "deleted" && (
            <SearchField
              className="notes-search"
              aria-label={place === "archive" ? "Search the archive" : "Search notes"}
              value={query}
              onChange={setQuery}
            >
              <Search size={14} aria-hidden />
              <Input placeholder={place === "archive" ? "Search the archive" : "Search"} />
              <Button className="icon-button" aria-label="Clear search">
                <X size={14} aria-hidden />
              </Button>
            </SearchField>
          )}
          {place !== "deleted" && tags.length > 0 && <TagFilter tags={tags} tag={tag} onPick={setPicked} />}
          {place !== "deleted" && p.loaded && (
            <GridList
              className="notes-list"
              aria-label={place === "archive" ? "Archived notes" : "Notes"}
              items={found}
              dependencies={[p.now, p.projects]}
              selectionMode="single"
              selectionBehavior="replace"
              disallowEmptySelection
              selectedKeys={note ? [note.id] : []}
              onSelectionChange={select}
              renderEmptyState={() => (
                <p className="empty">
                  {query.trim() || tag
                    ? "No notes found."
                    : place === "archive"
                      ? "Nothing is archived."
                      : "No notes yet."}
                </p>
              )}
            >
              {(d) => (
                <GridListItem className="note-row" textValue={noteTitle(d)}>
                  <span className="note-name">{noteTitle(d)}</span>
                  <span className="note-about">
                    <span>{since(d.updated, p.now)}</span> {noteSnippet(d) || "No text"}
                  </span>
                  {aboutNote(d, p.projects) !== "" && (
                    <span className="note-about note-row-tags">{aboutNote(d, p.projects)}</span>
                  )}
                </GridListItem>
              )}
            </GridList>
          )}
        </section>
        {note ? (
          <OpenNote
            key={note.id}
            store={p}
            note={note}
            known={tags}
            projects={p.projects}
            isNew={note.id === made}
            back={p.onLists && { to: "Notes", go: () => p.onSelect(null) }}
            previewing={previewing}
            onPreview={setPreviewing}
            follow={p.follow}
            onArchive={() => void archive(note)}
            onDelete={() => void remove(note)}
          />
        ) : (
          <p className="note-none">{p.loaded ? "No note selected" : ""}</p>
        )}
      </div>
      {p.children}
    </main>
  );
}

/** A note's project and tags on one line. */
const aboutNote = (d: Doc, projects: readonly Project[]) => {
  const project = projects.find((q) => q.id === noteProject(d));
  return [project ? project.title || "New Project" : "", noteTagLine(d)].filter((t) => t !== "").join(" · ");
};

interface OpenProps {
  store: Pick<NoteStore, "text" | "tag" | "setFormat" | "setProject">;
  note: Doc;
  /** The tags there are, to suggest. */
  known: readonly string[];
  projects: readonly Project[];
  isNew: boolean;
  /** On a phone, the screen this covers. */
  back?: { to: string; go(): void };
  /** Beside something else, closes it. */
  onClose?: () => void;
  previewing: boolean;
  onPreview(on: boolean): void;
  follow: Follow;
  onArchive(): void;
  onDelete(): void;
}

/** A note, open to edit. */
export function OpenNote({ store, note, known, projects, ...rest }: OpenProps) {
  return (
    <NoteEditor
      {...rest}
      title={store.text(note.id, "title")}
      body={store.text(note.id, "body")}
      name={noteTitle(note)}
      format={formatOf(note)}
      onFormat={(format) => void store.setFormat(note.id, format)}
      project={
        <ProjectChoice
          project={noteProject(note)}
          projects={projects}
          onPick={(project) => void store.setProject(note.id, project)}
        />
      }
      tags={
        <NoteTags
          tags={tagsOf(note)}
          known={known}
          onAdd={(add) => store.tag(note.id, { add })}
          onRemove={(remove) => void store.tag(note.id, { remove })}
        />
      }
      archived={isArchived(note)}
    />
  );
}

interface DeletedProps {
  notes: readonly DeletedNote[];
  now: number;
  onBringBack(id: string): void;
}

/** The deleted notes, each to bring back. */
function DeletedNotes({ notes, now, onBringBack }: DeletedProps) {
  if (notes.length === 0) return <p className="empty">Nothing has been deleted.</p>;
  return (
    <ul className="deleted-notes" aria-label="Deleted notes">
      {notes.map((d) => (
        <li key={d.id}>
          <span className="deleted-note">
            <span className="note-name">{deletedTitle(d)}</span>
            <span className="note-about">Deleted {since(d.at, now)}</span>
          </span>
          <Button aria-label={`Put back ${deletedTitle(d)}`} onPress={() => onBringBack(d.id)}>
            Put back
          </Button>
        </li>
      ))}
    </ul>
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
  /** The note's project and its tags, to change. */
  project: ReactNode;
  tags: ReactNode;
  back?: OpenProps["back"];
  onClose?: () => void;
  /** It's shown as it reads, if it's Markdown, rather than to edit. */
  previewing: boolean;
  onPreview(on: boolean): void;
  follow: Follow;
  archived: boolean;
  /** Archives it, or takes it out of the archive. */
  onArchive(): void;
  onDelete(): void;
}

function NoteEditor({
  title,
  body,
  name,
  isNew,
  project,
  tags,
  format,
  onFormat,
  back,
  onClose,
  previewing,
  onPreview,
  follow,
  archived,
  onArchive,
  onDelete,
}: EditorProps) {
  const [titleRef, titleProps] = useNoteText(title);
  const canPreview = format === "markdown";
  const preview = canPreview && previewing;
  return (
    <section className="note" aria-label="Note">
      {back && (
        <Button className="back-button" onPress={back.go}>
          <ChevronLeft size={22} aria-hidden /> {back.to}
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
        {canPreview && (
          <ToggleButton className="icon-button" aria-label="Preview" isSelected={preview} onChange={onPreview}>
            <Eye size={16} aria-hidden />
          </ToggleButton>
        )}
        <Button className="icon-button" aria-label={archived ? "Unarchive note" : "Archive note"} onPress={onArchive}>
          {archived ? <ArchiveRestore size={16} aria-hidden /> : <Archive size={16} aria-hidden />}
        </Button>
        <DialogTrigger>
          <Button className="icon-button" aria-label="Delete note">
            <Trash2 size={16} aria-hidden />
          </Button>
          <Modal className="modal" isDismissable>
            <Dialog className="dialog" role="alertdialog">
              {({ close }) => (
                <>
                  <Heading slot="title">Delete “{name}”?</Heading>
                  <p className="muted">It's deleted from your other devices too. You can put it back from Deleted.</p>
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
        {onClose && (
          <Button className="icon-button" aria-label="Close note" onPress={onClose}>
            <X size={16} aria-hidden />
          </Button>
        )}
      </header>
      {project}
      {tags}
      {/* The editor stays, with its undo history and its place. */}
      <NoteBody text={body} format={format} hidden={preview} />
      {preview && <NotePreview text={body} {...follow} />}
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
