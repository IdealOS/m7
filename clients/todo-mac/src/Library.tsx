import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  ChevronLeft,
  FileText,
  Film,
  Image as ImageIcon,
  ListMusic,
  Music,
  Search,
  X,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { useEffect, useState, useSyncExternalStore } from "react";
import type { ReactNode } from "react";
import {
  Button,
  Cell,
  Collection,
  Column,
  GridList,
  GridListItem,
  GridListLoadMoreItem,
  Input,
  ListBox,
  ListBoxItem,
  Popover,
  Row,
  SearchField,
  Select,
  SelectValue,
  Table,
  TableBody,
  TableHeader,
  TableLoadMoreItem,
} from "react-aria-components";
import type { SortDescriptor } from "react-aria-components";
import type { Backend } from "./backend.ts";
import { FileActions, FileMessage } from "./FileActions.tsx";
import { useFiles } from "./files.ts";
import type { Files } from "./files.ts";
import {
  COLUMNS,
  NAME,
  SECTIONS,
  about,
  details,
  hasFile,
  kindName,
  libraryList,
  libraryTitle,
  thumbnail,
  turned,
} from "./library.ts";
import type { Kind, LibraryList, ListState, Section } from "./library.ts";
import { PhotoViewer } from "./PhotoViewer.tsx";
import type { Doc } from "./sdk-types.ts";

type Listed = Exclude<Section, "query">;

/** What gathers a section's documents, to pick from, and what to call all of them. */
const GATHERED: Partial<Record<Listed, { kind: Kind; name: string; all: string }>> = {
  photos: { kind: "albums", name: "Album", all: "All photos" },
  music: { kind: "playlists", name: "Playlist", all: "All songs" },
};

/** The column that lists are by to begin with, the newest first, where it's one that shows. */
const BY_DATE: SortDescriptor = { column: "Added", direction: "descending" };

const ALL = "all";

function useList(make: () => LibraryList): [ListState, LibraryList] {
  const [list] = useState(make);
  useEffect(() => list.start(), [list]);
  return [useSyncExternalStore(list.subscribe, list.state), list];
}

interface Props {
  backend: Backend;
  section: Listed;
  /** The album or playlist to start with, for all of the section if there's none. */
  within: string | null;
  /** The document showing in the panel, or the photo showing large. */
  selected: Doc | null;
  onSelect(d: Doc | null): void;
  /** Shows what's in an album or playlist. */
  onOpenGathered(d: Doc): void;
  /** Changes when pictures that didn't load are worth another try. */
  tries: number;
  /** On a phone, where a document covers the list: goes back from the list to the lists. */
  onLists?: () => void;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** A part of the library: photos in a grid, and the rest in lists, to search and open. */
export function Library(p: Props) {
  const { backend, section, selected, onSelect } = p;
  const [query, setQuery] = useState("");
  const [within, setWithin] = useState(p.within);
  const [s, list] = useList(() => libraryList(backend, { kind: section, within: p.within ?? undefined, text: "" }));
  const files = useFiles(backend);
  const gathered = GATHERED[section];
  const [sort, setSort] = useState<SortDescriptor | null>(null);
  const columns = [NAME, ...COLUMNS[section]];
  const show = (id: string | null, text: string, by = sort) => {
    setWithin(id);
    setQuery(text);
    setSort(by);
    const column = columns.find((c) => c.name === by?.column);
    list.show({
      kind: section,
      within: id ?? undefined,
      text,
      sort: column && { column, descending: by?.direction === "descending" },
    });
  };
  // What a search finds comes the best match first.
  const newestFirst = !query.trim() && COLUMNS[section].some((c) => c.name === BY_DATE.column);
  const title = SECTIONS.find((x) => x.section === section)?.name ?? "";
  const nothing = !s.loaded ? "" : query.trim() ? "Nothing found." : "Nothing here yet.";
  const open = (d: Doc) => {
    if (d.type === "Album" || d.type === "Playlist") p.onOpenGathered(d);
    else if (hasFile(d)) files.open(d.id);
  };
  const photo = section === "photos" ? selected : null;
  const at = photo ? s.docs.findIndex((d) => d.id === photo.id) : -1;
  const step = (by: number) => {
    const to = at < 0 ? undefined : s.docs[at + by];
    return to && (() => onSelect(to));
  };
  // On a phone what's picked covers all this.
  const covered = p.onLists !== undefined && selected !== null;
  return (
    <main className="main">
      {p.onLists && (
        <Button className="back-button" onPress={p.onLists} isDisabled={covered}>
          <ChevronLeft size={22} aria-hidden /> Lists
        </Button>
      )}
      <header className="library-header" inert={covered}>
        <h1>{title}</h1>
        {gathered && (
          <Gathered
            backend={backend}
            {...gathered}
            selected={within}
            // Searching looks through all of them.
            onSelect={(id) => show(id, "")}
          />
        )}
        <SearchField
          className="notes-search library-search"
          aria-label={`Search ${title.toLowerCase()}`}
          value={query}
          onChange={(text) => show(null, text)}
        >
          <Search size={14} aria-hidden />
          <Input placeholder="Search" />
          <Button className="icon-button" aria-label="Clear search">
            <X size={14} aria-hidden />
          </Button>
        </SearchField>
      </header>
      {s.error && (
        <p className="error" role="alert">
          {s.error}
        </p>
      )}
      <div className="library">
        {section === "photos" ? (
          <GridList
            className="photo-grid"
            aria-label={title}
            layout="grid"
            onAction={(id) => onSelect(s.docs.find((d) => d.id === id) ?? null)}
            renderEmptyState={() => <p className="empty">{nothing}</p>}
          >
            <Collection items={s.docs} dependencies={[p.tries]}>
              {(d) => (
                <GridListItem className="photo" textValue={libraryTitle(d)}>
                  <Thumbnail backend={backend} doc={d} tries={p.tries} />
                </GridListItem>
              )}
            </Collection>
            {s.more && <GridListLoadMoreItem onLoadMore={list.more} scrollOffset={2} />}
          </GridList>
        ) : p.onLists ? (
          <GridList
            className="library-rows"
            aria-label={title}
            inert={covered}
            onAction={(id) => onSelect(s.docs.find((d) => d.id === id) ?? null)}
            renderEmptyState={() => <p className="empty">{nothing}</p>}
          >
            <Collection items={s.docs} dependencies={[p.tries]}>
              {(d) => (
                <GridListItem className="library-row" textValue={libraryTitle(d)}>
                  <span className="row-picture">
                    <Thumbnail backend={backend} doc={d} tries={p.tries} />
                  </span>
                  <span className="row-text">
                    <span className="row-title">{libraryTitle(d)}</span>
                    <span className="row-about">
                      {[section === "everything" ? kindName(d) : "", about(d)].filter(Boolean).join(" · ")}
                    </span>
                  </span>
                </GridListItem>
              )}
            </Collection>
            {s.more && <GridListLoadMoreItem onLoadMore={list.more} scrollOffset={2} />}
          </GridList>
        ) : (
          <div className={`library-list ${section}`}>
            <Table
              aria-label={title}
              sortDescriptor={sort ?? (newestFirst ? BY_DATE : undefined)}
              onSortChange={(by) => show(within, query, by)}
              selectionMode="single"
              selectionBehavior="replace"
              selectedKeys={selected ? [selected.id] : []}
              onSelectionChange={(keys) => {
                const id = keys === "all" ? undefined : [...keys][0];
                onSelect(s.docs.find((d) => d.id === id) ?? null);
              }}
              onRowAction={(id) => {
                const d = s.docs.find((x) => x.id === id);
                if (d) open(d);
              }}
            >
              <TableHeader>
                {columns.map(({ name }) => (
                  <Column key={name} id={name} isRowHeader={name === NAME.name} allowsSorting>
                    {({ sortDirection }) => (
                      <>
                        {name}
                        {sortDirection === "ascending" && <ArrowUp className="sort-arrow" size={12} aria-hidden />}
                        {sortDirection === "descending" && <ArrowDown className="sort-arrow" size={12} aria-hidden />}
                      </>
                    )}
                  </Column>
                ))}
              </TableHeader>
              <TableBody renderEmptyState={() => <p className="empty">{nothing}</p>}>
                <Collection items={s.docs}>
                  {(d) => (
                    <Row textValue={libraryTitle(d)}>
                      {columns.map(({ name, of }) => (
                        <Cell key={name}>{of(d)}</Cell>
                      ))}
                    </Row>
                  )}
                </Collection>
                {s.more && <TableLoadMoreItem onLoadMore={list.more} scrollOffset={2} />}
              </TableBody>
            </Table>
          </div>
        )}
        {selected && section !== "photos" && (
          <Panel
            backend={backend}
            doc={selected}
            files={files}
            tries={p.tries}
            onOpenGathered={p.onOpenGathered}
            onClose={() => onSelect(null)}
            backTo={p.onLists && title}
          />
        )}
      </div>
      {photo && (
        <PhotoViewer
          backend={backend}
          photo={photo}
          files={files}
          onPrevious={step(-1)}
          onNext={step(1)}
          onClose={() => onSelect(null)}
        />
      )}
      {p.children}
    </main>
  );
}

const ICONS: Record<string, LucideIcon> = {
  Document: FileText,
  Image: ImageIcon,
  Album: ImageIcon,
  Video: Film,
  Playlist: ListMusic,
};

interface ThumbnailProps {
  backend: Backend;
  doc: Doc;
  tries: number;
}

/** A document's small picture, loaded as it scrolls into view, or an icon while there's none. */
function Thumbnail({ backend, doc, tries }: ThumbnailProps) {
  // The try it failed on: it's tried again on the next.
  const [failed, setFailed] = useState<number | null>(null);
  const hash = thumbnail(doc);
  const Icon = ICONS[doc.type] ?? Music;
  if (!hash || failed === tries) return <Icon className="no-picture" size={28} aria-hidden />;
  return (
    <img
      src={backend.pictureUrl(hash)}
      alt={libraryTitle(doc)}
      loading="lazy"
      draggable={false}
      style={{ rotate: `${turned(doc)}deg` }}
      onError={() => setFailed(tries)}
    />
  );
}

interface GatheredProps {
  backend: Backend;
  kind: Kind;
  name: string;
  all: string;
  selected: string | null;
  onSelect(id: string | null): void;
}

/** Picks an album or a playlist, if there are any. */
function Gathered({ backend, kind, name, all, selected, onSelect }: GatheredProps) {
  const [{ docs }] = useList(() => libraryList(backend, { kind, text: "" }, true));
  // What's in a smart playlist is for the device's Music app to find.
  const found = docs.filter((d) => !d.data.smart);
  if (found.length === 0) return null;
  const items = [{ id: ALL, title: all }, ...found.map((d) => ({ id: d.id, title: libraryTitle(d) }))];
  return (
    <Select
      aria-label={name}
      selectedKey={selected ?? ALL}
      onSelectionChange={(id) => onSelect(id === ALL || id === null ? null : String(id))}
    >
      <Button className="select-button gathered">
        <SelectValue /> <ChevronDown size={14} aria-hidden />
      </Button>
      <Popover>
        <ListBox className="select-list gathered-list" items={items}>
          {({ title }) => <ListBoxItem>{title}</ListBoxItem>}
        </ListBox>
      </Popover>
    </Select>
  );
}

interface PanelProps extends ThumbnailProps {
  files: Files;
  onOpenGathered(d: Doc): void;
  onClose(): void;
  /** On a phone, the list this covers, to go back to. */
  backTo?: string;
}

/** What there is to know of a document, and its file. */
function Panel({ backend, doc, files, tries, onOpenGathered, onClose, backTo }: PanelProps) {
  const title = libraryTitle(doc);
  const inside = doc.type === "Album" ? "Show photos" : doc.type === "Playlist" && !doc.data.smart ? "Show songs" : "";
  return (
    <aside className="detail" aria-label={title}>
      <div className="detail-bar">
        {backTo === undefined ? (
          <Button className="icon-button" aria-label="Close" onPress={onClose}>
            <X size={16} aria-hidden />
          </Button>
        ) : (
          <Button className="back-button" onPress={onClose}>
            <ChevronLeft size={22} aria-hidden /> {backTo}
          </Button>
        )}
      </div>
      <div className="panel-picture">
        <Thumbnail key={doc.id} backend={backend} doc={doc} tries={tries} />
      </div>
      <h2 className="panel-title">{title}</h2>
      {hasFile(doc) && <FileActions doc={doc} files={files} />}
      {inside && (
        <div className="file-actions">
          <Button onPress={() => onOpenGathered(doc)}>{inside}</Button>
        </div>
      )}
      <FileMessage state={files.of(doc.id)} />
      <dl className="panel-details">
        {details(doc).map(({ name, value }) => (
          <div key={name}>
            <dt>{name}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
    </aside>
  );
}
