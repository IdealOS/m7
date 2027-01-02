// The Music app's views: what's in the library (albums, an album, artists,
// songs), what's coming up, and the bar that shows what's playing. Each reads
// the library and the player through accessors, so it follows both.

import {
  batch,
  button,
  each,
  effect,
  hstack,
  icon,
  image,
  label,
  listControl,
  MAX_QUEUE,
  memo,
  menu,
  nextSort,
  onCleanup,
  rect,
  signal,
  slider,
  split,
  table,
  toolbar,
  untrack,
  virtualList,
  vstack,
  type Column,
  type Repeat,
  type Sort,
  type UiNode,
} from "moxonkit";
import type { Shelving } from "./browse.ts";
import { clock, totals } from "./clock.ts";
import type { Collection } from "./collection.ts";
import { coverColor, initials, queueFrom, queuePlaces, sortBy, type Album, type Shelf, type Track } from "./library.ts";
import type { Player } from "./player.ts";
import { RATING_OPTIONS, ratingFrom, stars, storedMove, type Playlist } from "./playlists.ts";
import { withSort, type PlayerPlace } from "./remembered.ts";
import type { Stored } from "moxonkit";
import { countText } from "../../../sdk/src/count.ts";

export const TILE = 150;
export const GAP = 18;
const ROW = 34;
/** A song table's rows, closer together than other lists'. */
const TRACK_ROW = 30;
const PLAY = "Play";
const PLAY_NEXT = "Play next";
const ADD = "Add to Up Next";
/** The column browser's rows, closer still. */
const BROWSE_ROW = 24;
/** An action in a track's ⋯ menu: what it says, and what it does. */
type RowAction = [string, () => void];
const MOVE_UP = "Move up";
const MOVE_DOWN = "Move down";
const REMOVE = "Remove from playlist";
const FIND_COVER = "Find cover…";
const DELETE = "Delete from library";
const addTo = (name: string) => `Add to “${name}”`;

/** The playlists tracks can be added to: the listener's, not smart ones. */
const addable = (c: Collection) => c.playlists().filter((pl) => !pl.smart);

/** Add `ids` to the playlist whose "Add to" option `option` is. Whether it was one. */
function addToChosen(c: Collection, option: string, ids: string[]): boolean {
  const pl = addable(c).find((x) => addTo(x.name) === option);
  if (pl) c.add(pl, ids);
  return pl !== undefined;
}

/** Delete `tracks` from the library, taking them off Up Next first: audiod
 * couldn't play them. */
function deleteTracks(p: Player, c: Collection, name: string, tracks: readonly Track[]): void {
  const ids = tracks.map((t) => t.id);
  unqueue(p, ids);
  c.deleteTracks(name, ids);
}

/** Take tracks off Up Next, wherever they are in it. */
export function unqueue(p: Player, ids: readonly string[]): void {
  for (const at of queuePlaces(p.status()?.queue.map((q) => q.id) ?? [], ids)) p.remove(at);
}

/** Delete an album's songs from the library. */
const deleteAlbum = (p: Player, c: Collection, a: Album) => deleteTracks(p, c, `“${a.title}”`, a.tracks);

/** A track's rating, as stars that open a menu to change it. */
export function ratingMenu(c: Collection, t: () => Track | undefined): UiNode {
  return menu({
    label: () => stars(t()?.rating),
    class: "flat stars",
    w: 120,
    h: 26,
    hidden: () => t() === undefined,
    options: RATING_OPTIONS,
    onChoose: (o) => {
      const id = t()?.id;
      if (id) c.rate(id, ratingFrom(o));
    },
  });
}

/** Whether `id` is the track playing (or paused) now. */
function isCurrent(p: Player, id: string | undefined): boolean {
  const s = p.status();
  return id !== undefined && s?.current !== undefined && s?.current !== null && s.queue[s.current]?.id === id;
}

/** What marks the track playing in a list: ▶ playing, ‖ paused. */
function marker(p: Player): string {
  return p.status()?.state === "playing" ? "▶" : "‖";
}

/** A cover: the album's picture, or its initials on a colour of its own.
 * Clicking either calls `open`, if there is one. */
function cover(album: () => Album | undefined, size: number, open?: () => void): UiNode {
  return vstack(
    {},
    each(
      () => {
        const art = album()?.artwork;
        return art ? [art] : [];
      },
      (a) => a,
      (a) => image({ blob: a(), w: size, h: size, radius: 6, ...(open ? { onClick: open } : {}) }),
    ),
    button({
      label: () => initials(album()?.title ?? ""),
      color: () => coverColor(album()?.key ?? ""),
      text_color: "#ffffff",
      size: Math.round(size / 4),
      w: size,
      h: size,
      hidden: () => album()?.artwork !== undefined,
      onClick: () => open?.(),
    }),
  );
}

/**
 * Albums in a grid of `cols` columns, made as they scroll into view. The list
 * stays when the number of columns changes, as the window is resized: only its
 * rows' tiles are made again, in the same commit, so no frame goes without
 * them. (A new list has no rows until the compositor says which are in view.)
 * It scrolls to keep the album that was first in view on top. When `of`, whose
 * albums they are, changes, it goes back to the top. A right-click on an album
 * plays, queues or deletes it, or finds it a cover (`findCover`).
 */
export function albumGrid(
  p: Player,
  c: Collection,
  albums: () => Album[],
  cols: () => number,
  open: (a: Album) => void,
  findCover: (a: Album) => void,
  of: () => string = () => "",
): UiNode {
  const control = listControl();
  /** The first album in view, as the compositor last said. */
  let first = 0;
  let across = untrack(cols);
  effect(() => {
    const n = cols();
    if (n === across) return;
    across = n;
    untrack(() => control.scrollTo(Math.floor(first / n)));
  });
  let whose = untrack(of);
  effect(() => {
    const now = of();
    if (now === whose) return;
    whose = now;
    first = 0;
    untrack(() => control.scrollTo(0));
  });
  return virtualList(
    {
      count: () => Math.ceil(albums().length / cols()),
      rowHeight: TILE + 64,
      grow: 1,
      control,
      onVisibleRows: (row) => (first = row * untrack(cols)),
    },
    (row) =>
      each(
        () => [cols()],
        String,
        (n) =>
          hstack(
            { gap: GAP, padding: [8, 16, 0, 16] },
            ...Array.from({ length: n() }, (_, col) => {
              const album = () => albums()[row * n() + col];
              const go = () => {
                const a = album();
                if (a) open(a);
              };
              return vstack(
                {
                  w: TILE,
                  gap: 2,
                  hidden: () => album() === undefined,
                  contextMenu: () => [PLAY, PLAY_NEXT, ADD, FIND_COVER, DELETE, c.eraseChoice()],
                  onContextMenu: (o) => {
                    const a = album();
                    if (!a) return;
                    const ids = a.tracks.map((t) => t.id);
                    if (o === PLAY) p.play(ids, 0);
                    else if (o === DELETE) deleteAlbum(p, c, a);
                    else if (o === c.eraseChoice()) c.askErase(`“${a.title}”`, ids);
                    else if (o === FIND_COVER) findCover(a);
                    else p.enqueue(ids, o === PLAY_NEXT);
                  },
                },
                cover(album, TILE, go),
                button({ label: () => album()?.title ?? "", class: "flat", max_w: TILE, size: 13, onClick: go }),
                // One line, as the title is, so every tile is the same height.
                label({ text: () => album()?.artist ?? "", color: "$muted", size: 12, w: TILE, align: "center", truncate: true }),
              );
            }),
          ),
      ),
  );
}

/** The columns a song table can show, by key. */
const COLUMNS: Record<string, Column> = {
  order: { key: "order", title: "", width: 44, align: "right" },
  title: { key: "title", title: "Title", width: 180, grow: 1, sortable: true },
  artist: { key: "artist", title: "Artist", width: 170, sortable: true },
  album: { key: "album", title: "Album", width: 180, sortable: true },
  rating: { key: "rating", title: "Rating", width: 136, sortable: true },
  time: { key: "time", title: "Time", width: 64, align: "right", sortable: true },
  more: { key: "more", title: "", width: 48 },
};

/** Each song table's selected tracks, by the table's node id: a list a
 * selection is dropped on (a playlist in the sidebar) reads what came. */
const selections = new Map<number, () => string[]>();

/** The tracks selected in the song table whose node id is `source`, dragged
 * from it; none if it's no song table. */
export const draggedTracks = (source: number): string[] => selections.get(source)?.() ?? [];

/** What song tables remember between runs (set by `rememberViews` once the
 * window is built): column widths, and each view's sort. */
interface Remembered {
  widths: Stored<Record<string, number>>;
  sorts: Stored<Record<string, Sort>>;
}
let remembered: Remembered | undefined;

/** Song tables keep their column widths and sorts in `r` from now on. */
export function rememberViews(r: Remembered): void {
  remembered = r;
}

/** Column widths the listener dragged this run, by key, ahead of the
 * remembered ones while they're being stored. */
const [dragged, setDragged] = signal<Record<string, number>>({});
/** Every song table's column widths, by key. */
const widths = () => ({ ...remembered?.widths.value(), ...dragged() });

interface TableOptions {
  /** The first column, #, shows each track's number on its album. */
  number?: boolean;
  /** An artist column, showing this for a track. */
  artist?: (t: Track) => string | undefined;
  /** An album column. */
  album?: boolean;
  /** More actions for the ⋯ menu of the row that's `at` in `tracks`;
   * `sorted` says the table isn't in that order now. */
  actions?: (at: number, sorted: boolean) => RowAction[];
  /** Offers Remove from playlist, in the ⋯ and context menus, for the rows
   * at these places in `tracks`. */
  remove?: (at: number[]) => void;
  /** Which view this is (`songs`, `album`, `playlist:ID`): its sort is
   * remembered under it. */
  view?: () => string;
  /** Rows can be dragged to new places, while the table is in its own order
   * (a playlist's); the first column, #, shows each one's place. */
  onReorder?: (from: number, to: number) => void;
  /** What of the library it shows: when this changes, other songs are in the
   * rows, so none is selected any more, and it goes back to the top. */
  of?: () => string;
}

/** A row of a song table: a track, and where it is in the table's own order. */
interface Row {
  t: Track;
  at: number;
}

/**
 * Tracks in a table: click to select (Shift and Command for more), double-click
 * or Enter to play from there, click a column's title to sort by it (# puts
 * the table back in its own order), drag a column's edge to resize it; columns
 * wider than the table scroll sideways. A row's ⋯ menu acts on the selection
 * if the row is in it, or else on the row; a right-click's menu acts on the
 * selection (the click selects the row first, unless it's selected already).
 */
function trackTable(p: Player, c: Collection, tracks: () => Track[], opts: TableOptions): UiNode {
  // The table's own order has a column of its own when it means something.
  const numbered = opts.number || opts.onReorder !== undefined;
  const keys = ["order", "title", ...(opts.artist ? ["artist"] : []), ...(opts.album ? ["album"] : []), "rating", "time", "more"];
  // The sort chosen here, for the view it was chosen in; else the view's remembered one.
  const [picked, setPicked] = signal<{ view: string | undefined; sort: Sort | undefined } | undefined>(undefined);
  const sort = memo(() => {
    const view = opts.view?.();
    const mine = picked();
    const s = mine && mine.view === view ? mine.sort : view ? remembered?.sorts.value()[view] : undefined;
    return s && keys.includes(s.key) ? s : undefined;
  });
  const [selected, setSelected] = signal<number[]>([]);
  const rows = memo(() => tracks().map((t, at): Row => ({ t, at })));
  const shown = memo(() => {
    const s = sort();
    return s ? sortBy(rows(), (r) => r.t, s.key, s.dir) : rows();
  });
  const ids = () => shown().map((r) => r.t.id);
  const columns = () =>
    keys.map((k) => {
      const col = k === "order" && numbered ? { ...COLUMNS.order, title: "#", sortable: true } : COLUMNS[k];
      return { ...col, width: widths()[k] ?? col.width };
    });
  const play = (i: number) => {
    const q = queueFrom(ids(), i, MAX_QUEUE);
    p.play(q.tracks, q.start);
  };
  const sorted = () => sort() !== undefined && !(sort()?.key === "order" && sort()?.dir === "asc");
  /** The rows a menu acts on, as shown: the selection if row `i` is in it, or
   * there's no `i` (the context menu); else row `i`. */
  const chosen = (i?: number) => (i === undefined || selected().includes(i) ? selected() : [i]).filter((j) => shown()[j] !== undefined);
  // The context menu's items are read when it opens, before the app hears of
  // the row the click selected, so they don't depend on the selection.
  const items = () => [PLAY, PLAY_NEXT, ADD, ...addable(c).map((pl) => addTo(pl.name)), ...(opts.remove ? [REMOVE] : []), DELETE, c.eraseChoice()];
  const choose = (rows: number[], o: string) => {
    const ids = rows.map((j) => shown()[j].t.id);
    if (ids.length === 0 || addToChosen(c, o, ids)) return;
    if (o === PLAY) return rows.length === 1 ? play(rows[0]) : p.play(ids, 0);
    if (o === REMOVE) return opts.remove?.(rows.map((j) => shown()[j].at));
    if (o === DELETE || o === c.eraseChoice()) {
      const gone = [...new Map(rows.map((j) => [shown()[j].t.id, shown()[j].t])).values()];
      const name = gone.length === 1 ? `“${gone[0].title}”` : countText(gone.length, "song", "songs");
      if (o === c.eraseChoice()) return c.askErase(name, gone.map((t) => t.id));
      setSelected([]);
      return deleteTracks(p, c, name, gone);
    }
    if (o === PLAY_NEXT || o === ADD) p.enqueue(ids, o === PLAY_NEXT);
  };
  const control = listControl();
  const of = opts.of;
  if (of) {
    let whose = untrack(of);
    effect(() => {
      const now = of();
      if (now === whose) return;
      whose = now;
      untrack(() => {
        setSelected([]);
        control.scrollTo(0);
      });
    });
  }
  const node = table(
    {
      control,
      count: () => shown().length,
      rowHeight: TRACK_ROW,
      grow: 1,
      columns,
      sort,
      selectable: "multiple",
      selected,
      onSelectionChange: setSelected,
      onActivate: play,
      // The selection drags onto a playlist in the sidebar.
      dragOut: true,
      contextMenu: items,
      onContextMenu: (o) => choose(chosen(), o),
      // Rows change places when sorted, so what was selected isn't any more.
      onSort: (key) => {
        const view = opts.view?.();
        const next = nextSort(sort(), key);
        batch(() => {
          setPicked({ view, sort: next });
          setSelected([]);
        });
        if (view && remembered) remembered.sorts.save(withSort(remembered.sorts.value(), view, next));
      },
      onColumnsChange: (w) => {
        const all = { ...widths(), ...w };
        setDragged((old) => ({ ...old, ...w }));
        remembered?.widths.save(all);
      },
      onReorder: opts.onReorder,
      // Dragging a row moves it in the table's own order, so only in that order.
      reorderable: () => sort() === undefined || (sort()?.key === "order" && sort()?.dir === "asc"),
    },
    (i) => {
      const row = () => shown()[i];
      const t = () => row()?.t;
      const current = () => isCurrent(p, t()?.id);
      const number = () => {
        const r = row();
        if (!r) return "";
        if (opts.number) return String(r.t.trackNumber ?? "");
        return opts.onReorder ? String(r.at + 1) : "";
      };
      const cells: Record<string, () => UiNode> = {
        order: () =>
          hstack(
            { justify: "end", align: "center" },
            icon({ name: () => (p.status()?.state === "playing" ? "volume-2" : "pause"), color: "$accent", hidden: () => !current() }),
            label({ text: number, color: "$muted", size: 13, hidden: current }),
          ),
        title: () => label({ text: () => t()?.title ?? "", truncate: true, class: () => (current() ? "current" : "") }),
        artist: () => label({ text: () => (opts.artist && t() ? (opts.artist(t()!) ?? "") : ""), color: "$muted", size: 13, truncate: true }),
        album: () => label({ text: () => t()?.album ?? "", color: "$muted", size: 13, truncate: true }),
        rating: () => ratingMenu(c, t),
        time: () => label({ text: () => clock(t()?.duration), color: "$muted", size: 13, align: "right" }),
        more: () => {
          const actions = () => {
            const r = row();
            return r && opts.actions ? opts.actions(r.at, sorted()) : [];
          };
          return menu({
            icon: "ellipsis",
            class: "flat",
            h: 26,
            options: () => [...actions().map(([name]) => name), ...items()],
            onChoose: (o) => {
              const action = actions().find(([name]) => name === o);
              if (action) return action[1]();
              choose(chosen(i), o);
            },
          });
        },
      };
      return hstack({ align: "center", hidden: () => t() === undefined }, ...keys.map((k) => cells[k]()));
    },
  );
  selections.set(node.id, () => selected().map((j) => shown()[j]?.t.id).filter((id): id is string => id !== undefined));
  onCleanup(() => selections.delete(node.id));
  return node;
}

/** An album: its cover (or a button that finds it one), what it is, and its tracks. */
export function albumPage(p: Player, c: Collection, album: () => Album | undefined, findCover: (a: Album) => void): UiNode {
  const ids = () => album()?.tracks.map((t) => t.id) ?? [];
  const shuffle = () => {
    const n = ids().length;
    if (n === 0) return;
    p.setShuffle(true);
    p.play(ids(), Math.floor(Math.random() * n));
  };
  return vstack(
    { grow: 1, gap: 12 },
    hstack(
      { gap: 20, align: "end", padding: [4, 16] },
      cover(album, 180),
      vstack(
        { gap: 6, grow: 1 },
        label({ text: () => album()?.title ?? "", class: "album-title" }),
        label({ text: () => album()?.artist ?? "", size: 17 }),
        label({
          text: () => {
            const a = album();
            if (!a) return "";
            return [a.year, totals(a.tracks.map((t) => t.duration))].filter(Boolean).join(" · ");
          },
          color: "$muted",
          size: 13,
        }),
        hstack(
          { gap: 8, padding: [6, 0, 0, 0] },
          button({ icon: "play", label: "Play", class: "primary", onClick: () => p.play(ids(), 0) }),
          button({ icon: "shuffle", label: "Shuffle", onClick: shuffle }),
          button({ icon: "list-start", label: "Play next", onClick: () => p.enqueue(ids(), true) }),
          menu({
            label: "Add to playlist",
            hidden: () => addable(c).length === 0,
            options: () => addable(c).map((pl) => addTo(pl.name)),
            onChoose: (o) => void addToChosen(c, o, ids()),
          }),
          button({
            icon: "image",
            label: "Find cover",
            hidden: () => album()?.artwork !== undefined,
            onClick: () => {
              const a = album();
              if (a) findCover(a);
            },
          }),
          button({
            icon: "trash-2",
            label: "Delete",
            onClick: () => {
              const a = album();
              if (a) deleteAlbum(p, c, a);
            },
          }),
        ),
      ),
    ),
    trackTable(p, c, () => album()?.tracks ?? [], {
      view: () => "album",
      number: true,
      // A track's artist only when it isn't the album's.
      artist: (t) => (t.artist && t.artist !== album()?.artist ? t.artist : undefined),
    }),
  );
}

/** Songs, as a table made as it scrolls into view; `of` says which of the
 * library's they are (see `TableOptions.of`). */
export function songList(p: Player, c: Collection, songs: () => Track[], of?: () => string): UiNode {
  return trackTable(p, c, songs, { view: () => "songs", artist: (t) => t.artist, album: true, of });
}

/** A column of the column browser: what it's of, and what's in it. */
export interface BrowseColumn {
  one: string;
  many: string;
  column: () => Shelving;
  /** One of its names was picked, or null for All. */
  pick: (name: string | null) => void;
}

export interface SongsProps {
  songs: () => Track[];
  /** Whether the column browser is over the songs. */
  browsing: () => boolean;
  /** Its columns, each narrowing the next; the last one's tracks are shown. */
  columns: readonly BrowseColumn[];
  /** Its share of the height, and what dragging the divider makes it. */
  ratio: () => number;
  setRatio: (r: number) => void;
}

/** Every song, with the column browser over them if the listener wants that. */
export function songsPage(p: Player, c: Collection, props: SongsProps): UiNode {
  const { columns } = props;
  const last = columns[columns.length - 1];
  const picked = () => columns.map(({ column }) => column().names[column().at] ?? "").join("\n");
  return each(
    () => [props.browsing()],
    String,
    (browsing) =>
      browsing()
        ? split(
            { ratio: props.ratio, vertical: true, grow: 1, onChange: props.setRatio },
            hstack({ grow: 1, align: "stretch", class: "border-top" }, ...columns.flatMap((col, i) => [...(i > 0 ? [rect({ w: 1, class: "browse-divider" })] : []), browseColumn(col)])),
            songList(p, c, () => last.column().tracks, picked),
          )
        : songList(p, c, props.songs),
    { grow: 1 },
  );
}

/** One column of the browser: its title, All, then its names. */
function browseColumn({ one, many, column, pick }: BrowseColumn): UiNode {
  const names = memo(() => column().names, (a, b) => a.length === b.length && a.every((n, i) => n === b[i]));
  const control = listControl();
  // With other names in it, what's picked (or All) is put in view.
  effect(() => {
    names();
    untrack(() => control.scrollTo(column().at + 1));
  });
  return vstack(
    { grow: 1, w: 0, min_w: 0 },
    hstack({ padding: [4, 10], class: "browse-title" }, label({ text: one, size: 13, weight: "bold" })),
    virtualList(
      {
        count: () => names().length + 1,
        rowHeight: BROWSE_ROW,
        grow: 1,
        control,
        selectable: "single",
        selected: () => [column().at + 1],
        onSelectionChange: (rows) => {
          if (rows[0] !== undefined) pick(rows[0] === 0 ? null : (names()[rows[0] - 1] ?? null));
        },
      },
      (i) =>
        hstack(
          { align: "center", padding: [0, 10] },
          label({
            text: () => (i === 0 ? `All (${countText(names().length, one, many)})` : (names()[i - 1] ?? "")),
            size: 13,
            truncate: true,
            grow: 1,
          }),
        ),
    ),
  );
}

/** A playlist's heading: its name, what it holds, and what can be done with it. */
function playlistHeading(
  p: Player,
  list: () => Playlist | undefined,
  ids: () => string[],
  about: () => string,
  edit: () => void,
  remove: () => void,
): UiNode {
  const shuffle = () => {
    const n = ids().length;
    if (n === 0) return;
    p.setShuffle(true);
    p.play(ids(), Math.floor(Math.random() * n));
  };
  const play = () => {
    const q = queueFrom(ids(), 0, MAX_QUEUE);
    p.play(q.tracks, q.start);
  };
  const fixed = () => list()?.builtIn === true;
  return vstack(
    { gap: 6, padding: [14, 16, 4, 16] },
    label({ text: () => list()?.name ?? "", class: "album-title" }),
    label({ text: about, color: "$muted", size: 13 }),
    hstack(
      { gap: 8, padding: [6, 0, 0, 0] },
      button({ icon: "play", label: "Play", class: "primary", onClick: play }),
      button({ icon: "shuffle", label: "Shuffle", onClick: shuffle }),
      label({ text: "", grow: 1 }),
      button({ label: () => (list()?.smart ? "Edit rules" : "Rename"), hidden: fixed, onClick: edit }),
      button({ label: "Delete", hidden: fixed, onClick: remove }),
    ),
  );
}

/** Songs, with a total time: "12 songs, 48 min". */
const songCount = (tracks: Track[]) => totals(tracks.map((t) => t.duration));

/** A playlist the listener made: its tracks in their order, to play, reorder
 * (by dragging a row, or Move up and Move down in its ⋯ menu) and remove. */
export function playlistPage(
  p: Player,
  c: Collection,
  list: () => Playlist | undefined,
  entries: () => { at: number; track: Track }[],
  edit: () => void,
  remove: () => void,
): UiNode {
  const ids = () => entries().map((e) => e.track.id);
  const about = () => (entries().length === 0 ? "No songs yet. Add them from a song's ⋯ menu." : songCount(entries().map((e) => e.track)));
  // Dragging a row and its Move up and Move down make the same move: shown row
  // `from` to shown place `to`, past tracks no longer in the library.
  const moveRow = (from: number, to: number) => {
    const pl = list();
    const m = storedMove(entries(), from, to);
    if (pl && m) c.move(pl, m[0], m[1]);
  };
  return vstack(
    { grow: 1, gap: 12 },
    playlistHeading(p, list, ids, about, edit, remove),
    trackTable(p, c, () => entries().map((e) => e.track), {
      view: () => `playlist:${list()?.id ?? ""}`,
      artist: (t) => t.artist,
      album: true,
      onReorder: moveRow,
      actions: (i, sorted) => {
        // Moving up and down is in the playlist's own order, so not while sorted.
        const actions: RowAction[] = [];
        if (!sorted && i > 0) actions.push([MOVE_UP, () => moveRow(i, i - 1)]);
        if (!sorted && i < entries().length - 1) actions.push([MOVE_DOWN, () => moveRow(i, i + 1)]);
        return actions;
      },
      remove: (rows) => {
        const pl = list();
        const at = rows.map((i) => entries()[i]?.at).filter((a): a is number => a !== undefined);
        if (pl && at.length > 0) c.removeAt(pl, at);
      },
    }),
  );
}

/** A smart playlist: what its rule finds, kept current by a live query. */
export function smartPage(
  p: Player,
  c: Collection,
  list: () => Playlist | undefined,
  tracks: () => Track[],
  rule: () => string,
  ready: () => boolean,
  edit: () => void,
  remove: () => void,
): UiNode {
  const ids = () => tracks().map((t) => t.id);
  const about = () => [rule(), ready() ? (tracks().length === 0 ? "nothing matches yet" : songCount(tracks())) : ""].filter(Boolean).join(" — ");
  return vstack(
    { grow: 1, gap: 12 },
    playlistHeading(p, list, ids, about, edit, remove),
    trackTable(p, c, tracks, { view: () => `playlist:${list()?.id ?? ""}`, artist: (t) => t.artist, album: true }),
  );
}

export interface ArtistsProps {
  artists: () => Shelf[];
  /** The name of the artist last picked, or null. Kept by the caller, so it's
   * still picked on coming back from an album. */
  picked: () => string | null;
  pick: (name: string) => void;
  /** The list's share of the width, and what dragging the divider makes it. */
  ratio: () => number;
  setRatio: (r: number) => void;
  /** How many albums fit across the panel. */
  cols: () => number;
  open: (a: Album) => void;
  findCover: (a: Album) => void;
}

/**
 * Artists in a list, and the picked one's albums in a panel beside it. While
 * the one picked isn't in the list (none is yet, or a search leaves it out),
 * the first is shown.
 */
export function artistsPage(p: Player, c: Collection, props: ArtistsProps): UiNode {
  const { artists } = props;
  const at = memo(() => Math.max(0, artists().findIndex((a) => a.name === props.picked())));
  const artist = () => artists()[at()];
  const control = listControl();
  // Coming back to an artist far down the list, it's in view.
  untrack(() => {
    if (at() > 0) control.scrollTo(at());
  });
  const list = virtualList(
    {
      count: () => artists().length,
      rowHeight: ROW,
      grow: 1,
      control,
      selectable: "single",
      selected: () => (artist() ? [at()] : []),
      onSelectionChange: (rows) => {
        const a = artists()[rows[0]];
        if (a) props.pick(a.name);
      },
    },
    (i) => {
      const a = () => artists()[i];
      return hstack(
        { gap: 12, align: "center", padding: [0, 16], hidden: () => a() === undefined },
        label({ text: () => a()?.name ?? "", truncate: true, grow: 1 }),
        label({ text: () => String(a()?.albums.length ?? ""), color: "$muted", size: 13 }),
      );
    },
  );
  const about = () => {
    const albums = artist()?.albums ?? [];
    return `${countText(albums.length, "album", "albums")}, ${songCount(albums.flatMap((a) => a.tracks))}`;
  };
  return split(
    { ratio: props.ratio, grow: 1, onChange: props.setRatio, hidden: () => artists().length === 0 },
    list,
    vstack(
      { grow: 1, gap: 2 },
      vstack(
        { gap: 2, padding: [4, 16] },
        label({ text: () => artist()?.name ?? "", size: 17, weight: "bold", truncate: true }),
        label({ text: about, color: "$muted", size: 13 }),
      ),
      albumGrid(p, c, () => artist()?.albums ?? [], props.cols, props.open, props.findCover, () => artist()?.name ?? ""),
    ),
  );
}

/** Genres or years, each opening its albums. */
export function shelfList(shelves: () => Shelf[], open: (s: Shelf) => void): UiNode {
  return virtualList({ count: () => shelves().length, rowHeight: ROW, grow: 1 }, (i) => {
    const shelf = () => shelves()[i];
    return hstack(
      { gap: 12, align: "center", padding: [0, 16], h: ROW, hidden: () => shelf() === undefined },
      button({ label: () => shelf()?.name ?? "", class: "flat", onClick: () => shelf() && open(shelf()!) }),
      label({ text: "", grow: 1 }),
      label({
        text: () => {
          const n = shelf()?.albums.length ?? 0;
          return countText(n, "album", "albums");
        },
        color: "$muted",
        size: 13,
      }),
    );
  });
}

/** The queue item playing (or paused) now, if any. */
function playingItem(p: Player) {
  const s = p.status();
  return s?.current !== undefined && s?.current !== null ? s.queue[s.current] : undefined;
}

/** What's playing and what comes after, from audiod's queue. */
function upNext(p: Player): UiNode {
  const queue = () => p.status()?.queue ?? [];
  return virtualList({ count: () => queue().length, rowHeight: ROW, grow: 1 }, (i) => {
    const item = () => queue()[i];
    const current = () => p.status()?.current === i;
    return hstack(
      { gap: 12, align: "center", padding: [0, 16], h: ROW, hidden: () => item() === undefined },
      label({ text: () => (current() ? marker(p) : String(i + 1)), w: 36, color: () => (current() ? "$accent" : "$muted") }),
      button({ label: () => item()?.title ?? "", class: () => (current() ? "flat current" : "flat"), onClick: () => p.jump(i) }),
      label({ text: "", grow: 1 }),
      label({
        text: () => [item()?.artist, item()?.album].filter(Boolean).join(" — "),
        color: "$muted",
        size: 13,
        max_w: 200,
      }),
      label({ text: () => clock(item()?.duration), w: 48, color: "$muted", size: 13 }),
      button({ icon: "x", class: "flat", onClick: () => p.remove(i) }),
    );
  });
}

const REPEATS: Repeat[] = ["off", "all", "one"];

/** Where the track playing is: its time so far, a slider that seeks, and its length. */
function progress(p: Player, opts: { size: number; time: number }): UiNode {
  const idle = () => playingItem(p) === undefined;
  const duration = () => p.status()?.duration ?? playingItem(p)?.duration ?? 0;
  return hstack(
    { gap: 8, align: "center" },
    label({ text: () => (idle() ? "" : clock(p.position())), w: opts.time, color: "$muted", size: opts.size }),
    // Whole seconds (its step): while playing, the position moves on four times a
    // second, but the slider then changes once a second.
    slider({ value: () => Math.floor(p.position()), min: 0, max: () => Math.max(1, duration()), step: 1, grow: 1, onChange: p.seek }),
    label({ text: () => (idle() ? "" : clock(duration())), w: opts.time, color: "$muted", size: opts.size }),
  );
}

/** Shuffle, previous, play or pause, next, and repeat (off, all, one): shuffle
 * and repeat show the accent while they're on. */
function transport(p: Player): UiNode {
  const repeat = () => p.status()?.repeat ?? "off";
  const nextRepeat = () => REPEATS[(REPEATS.indexOf(repeat()) + 1) % REPEATS.length];
  return hstack(
    { gap: 6, justify: "center", align: "center" },
    button({
      icon: "shuffle",
      class: () => (p.status()?.shuffle ? "flat on" : "flat"),
      onClick: () => p.setShuffle(!(p.status()?.shuffle ?? false)),
    }),
    button({ icon: "skip-back", class: "flat", onClick: p.previous }),
    button({ icon: () => (p.status()?.state === "playing" ? "pause" : "play"), class: "primary", w: 44, onClick: p.toggle }),
    button({ icon: "skip-forward", class: "flat", onClick: p.next }),
    button({
      icon: () => (repeat() === "one" ? "repeat-1" : "repeat"),
      class: () => (repeat() === "off" ? "flat" : "flat on"),
      onClick: () => p.setRepeat(nextRepeat()),
    }),
  );
}

/** The volume: an icon for how loud, and a slider. */
function volume(p: Player): UiNode {
  return hstack(
    { gap: 8, align: "center" },
    icon({ name: () => (p.volume() === 0 ? "volume-x" : p.volume() < 0.5 ? "volume-1" : "volume-2"), color: "$muted" }),
    slider({ value: p.volume, min: 0, max: 1, step: 0.01, w: 130, onChange: p.setVolume }),
  );
}

/** The bar along the bottom or the top (`place`): what's playing, where it is,
 * and the controls, with a button that moves it to the other end (`move`). Its
 * cover opens the Now Playing page (`show`); `albumOf` finds a track's album in
 * the library, for the cover. */
export function nowPlaying(
  p: Player,
  c: Collection,
  trackOf: (id: string) => Track | undefined,
  albumOf: (id: string) => Album | undefined,
  show: () => void,
  place: PlayerPlace,
  move: () => void,
): UiNode {
  const item = () => playingItem(p);
  const album = () => {
    const it = item();
    return it ? albumOf(it.id) : undefined;
  };
  return toolbar(
    { padding: [8, 16], gap: 16, align: "center", class: place === "top" ? "border-bottom" : "" },
    cover(album, 52, show),
    vstack(
      { gap: 2, w: 230 },
      label({ text: () => item()?.title ?? "Not playing", weight: "bold", max_w: 230 }),
      label({
        text: () => [item()?.artist, item()?.album].filter(Boolean).join(" — "),
        color: "$muted",
        size: 12,
        max_w: 230,
      }),
      ratingMenu(c, () => {
        const it = item();
        return it ? trackOf(it.id) : undefined;
      }),
    ),
    vstack({ gap: 4, grow: 1 }, transport(p), progress(p, { size: 12, time: 52 })),
    volume(p),
    button({ icon: place === "top" ? "panel-bottom" : "panel-top", class: "flat", onClick: move }),
  );
}

/** How wide the Now Playing page's cover is. */
export const BIG_COVER = 320;

/** Now Playing: the track playing large, with its cover, where it is and the
 * controls, and Up Next beside it. Its album's name opens the album. */
export function nowPlayingPage(
  p: Player,
  c: Collection,
  trackOf: (id: string) => Track | undefined,
  albumOf: (id: string) => Album | undefined,
  open: (a: Album) => void,
): UiNode {
  const item = () => playingItem(p);
  const track = () => {
    const it = item();
    return it ? trackOf(it.id) : undefined;
  };
  const album = () => {
    const it = item();
    return it ? albumOf(it.id) : undefined;
  };
  const queued = () => p.status()?.queue.length ?? 0;
  return hstack(
    { grow: 1, gap: 28, padding: [18, 16, 8, 24], align: "start" },
    vstack(
      { gap: 8, w: BIG_COVER, align: "start" },
      cover(album, BIG_COVER),
      vstack({ padding: [8, 0, 0, 0] }, label({ text: () => item()?.title ?? "Not playing", size: 22, weight: "bold", w: BIG_COVER })),
      label({ text: () => item()?.artist ?? "", size: 16, w: BIG_COVER, hidden: () => !item()?.artist }),
      button({
        label: () => album()?.title ?? item()?.album ?? "",
        class: "flat",
        max_w: BIG_COVER,
        size: 14,
        hidden: () => album() === undefined,
        onClick: () => {
          const a = album();
          if (a) open(a);
        },
      }),
      label({
        text: () => [track()?.genre, album()?.year].filter(Boolean).join(" · "),
        color: "$muted",
        size: 13,
        hidden: () => !track()?.genre && album()?.year === undefined,
      }),
      ratingMenu(c, track),
      vstack({ gap: 10, padding: [10, 0, 0, 0], w: BIG_COVER, hidden: () => item() === undefined }, progress(p, { size: 13, time: 56 }), transport(p)),
      label({ text: "Play an album or a song, and it shows here.", color: "$muted", hidden: () => item() !== undefined }),
    ),
    vstack(
      { grow: 1, gap: 6, align: "stretch" },
      hstack(
        { gap: 10, align: "center", padding: [0, 16] },
        label({ text: "Up Next", size: 17, weight: "bold", grow: 1 }),
        button({ icon: "list-x", label: "Clear", hidden: () => queued() === 0, onClick: p.clear }),
      ),
      hstack({ padding: [0, 16], hidden: () => queued() > 0 }, label({ text: "Nothing up next.", color: "$muted" })),
      upNext(p),
    ),
  );
}
