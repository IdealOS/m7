// Music: the library of Track documents, and playback through audiod.
//
// On the left, a search and the ways in: albums, artists, genres, years, songs,
// and Now Playing (the track playing, large, with Up Next beside it), then
// playlists: smart ones built in, and the listener's own. Opening an album shows
// its tracks; playing one plays the album from there. audiod owns the queue, so
// music keeps playing when this window closes,
// and the bar along the bottom (or the top, if the listener puts it there)
// follows it whoever changes it (the top bar, `osctl audio`, another window).

import style from "./style.css";
import { batch, button, db, each, effect, eraseDialog, findAction, hstack, icon, label, listStatus, memo, onCleanup, openWindow, signal, split, textControl, textField, virtualList, vstack, type AppAction } from "moxonkit";
import { albumOf, artistOf, genreOf, shelve } from "./browse.ts";
import { collection } from "./collection.ts";
import { coverDialog } from "./covers.ts";
import { playlistDialog, type Draft } from "./dialog.ts";
import {
  albumMatches,
  albumsOf,
  artistsOf,
  genresOf,
  matches,
  shelfMatches,
  songsOf,
  tracksOf,
  TYPE,
  words,
  yearsOf,
  type Album,
  type Shelf,
} from "./library.ts";
import { player } from "./player.ts";
import { BUILT_IN, describe, entriesOf, freshName, smartQuery, type Playlist, type Rule } from "./playlists.ts";
import { BROWSER_KEY, browserFrom, COLUMNS_KEY, PLAYER_KEY, playerFrom, SORTS_KEY, sortsFrom, widthsFrom, type PlayerPlace } from "./remembered.ts";
import { stored } from "moxonkit";
import { albumGrid, albumPage, artistsPage, draggedTracks, GAP, nowPlaying, nowPlayingPage, playlistPage, rememberViews, shelfList, smartPage, songsPage, TILE, unqueue } from "./views.ts";
import { countText } from "../../../sdk/src/count.ts";

type Section = "albums" | "artists" | "genres" | "years" | "songs" | "playing";

/** Where the main area is: a section, or something opened from one. */
type Route =
  | { kind: Section }
  | { kind: "album"; key: string }
  | { kind: "genre"; name: string }
  | { kind: "year"; name: string }
  | { kind: "playlist"; id: string };

const SECTIONS: [Section, string, string][] = [
  ["albums", "Albums", "disc-3"],
  ["artists", "Artists", "mic-vocal"],
  ["genres", "Genres", "guitar"],
  ["years", "Years", "calendar"],
  ["songs", "Songs", "music"],
  ["playing", "Now Playing", "audio-lines"],
];
/** How tall the sidebar's rows are. */
const SIDE_ROW = 30;

/** The pages a section opens onto, whose albums a grid shows. */
type ShelfKind = "genre" | "year";

const WIDTH = 1120;
const [width, setWidth] = signal(WIDTH);
const [ratio, setRatio] = signal(0.2);
/** The artists list's share of the main area; their albums have the rest. */
const [artistRatio, setArtistRatio] = signal(0.3);
/** The column browser's share of the height over the songs. */
const [browserRatio, setBrowserRatio] = signal(0.32);

const searchField = textControl();

/** What Music does, by name, besides finding: set once the window is built. */
let views: () => AppAction[] = () => [];
const MENU = ["find", "music.browser", "music.player-place"].map((action) => ({ action }));

const win = await openWindow({ title: "Music", width: WIDTH, height: 740, style, menu: MENU, actions: () => [findAction(searchField, "Find Music"), ...views()] }, () => {
  const docs = db.live({ type: TYPE, limit: 10_000 });
  const p = player();
  const c = collection();
  rememberViews({ widths: stored(COLUMNS_KEY, widthsFrom), sorts: stored(SORTS_KEY, sortsFrom) });
  // The bar goes where it was last put: here at once, and in later runs.
  const storedPlace = stored(PLAYER_KEY, playerFrom);
  const [chosenPlace, setChosenPlace] = signal<PlayerPlace | null>(null);
  const place = () => chosenPlace() ?? storedPlace.value();
  const movePlayer = () => {
    const to = place() === "top" ? "bottom" : "top";
    setChosenPlace(to);
    storedPlace.save(to);
  };
  // Whether songs have the column browser over them: remembered the same way.
  const storedBrowser = stored(BROWSER_KEY, browserFrom);
  const [chosenBrowser, setChosenBrowser] = signal<boolean | null>(null);
  const browsing = () => chosenBrowser() ?? storedBrowser.value();
  const toggleBrowser = () => {
    const on = !browsing();
    batch(() => {
      setChosenBrowser(on);
      // Asked for from another page, it's to see it, so go there.
      if (on && route().kind !== "songs") go("songs");
    });
    storedBrowser.save(on);
  };
  views = () => [
    { id: "music.browser", label: browsing() ? "Hide Column Browser" : "Show Column Browser", run: toggleBrowser },
    { id: "music.player-place", label: place() === "top" ? "Player at Bottom" : "Player at Top", run: movePlayer },
  ];
  const [draft, setDraft] = signal<Draft | null>(null);
  /** The album a cover is being found for. */
  const [coverless, setCoverless] = signal<Album | null>(null);
  const [routes, setRoutes] = signal<Route[]>([{ kind: "albums" }]);
  const [search, setSearch] = signal("");
  /** The artist picked in the artists list, by name. */
  const [artist, setArtist] = signal<string | null>(null);

  const route = () => routes()[routes().length - 1];
  // The section the first route is (pages opened from it are pushed on top).
  const section = (): Section | null => SECTIONS.find(([s]) => s === routes()[0].kind)?.[0] ?? null;
  const go = (s: Section) => setRoutes([{ kind: s }]);
  const push = (r: Route) => setRoutes((rs) => [...rs, r]);
  const back = () => setRoutes((rs) => (rs.length > 1 ? rs.slice(0, -1) : rs));

  const tracks = memo(() => tracksOf(docs()));
  const albums = memo(() => albumsOf(tracks()));
  const artists = memo(() => artistsOf(albums()));
  const ws = memo(() => words(search()), (a, b) => a.join(" ") === b.join(" "));
  const shownAlbums = memo(() => albums().filter((a) => albumMatches(a, ws())));
  const genres = memo(() => genresOf(albums()));
  const years = memo(() => yearsOf(albums()));
  const shown = (shelves: () => Shelf[]) => memo(() => (ws().length === 0 ? shelves() : shelves().filter((s) => shelfMatches(s, ws()))));
  const shownArtists = shown(artists);
  const shownGenres = shown(genres);
  const shownYears = shown(years);
  const songs = memo(() => songsOf(tracks().filter((t) => matches(t, ws()))));
  // The column browser: each column has what the ones before it leave.
  const [genre, setGenre] = signal<string | null>(null);
  const [byArtist, setByArtist] = signal<string | null>(null);
  const [onAlbum, setOnAlbum] = signal<string | null>(null);
  const genreColumn = memo(() => shelve(songs(), genreOf, genre()));
  const artistColumn = memo(() => shelve(genreColumn().tracks, artistOf, byArtist()));
  const albumColumn = memo(() => shelve(artistColumn().tracks, albumOf, onAlbum()));
  const openAlbum = (a: Album) => {
    const r = route();
    if (r.kind !== "album" || r.key !== a.key) push({ kind: "album", key: a.key });
  };
  const openShelf = (kind: ShelfKind) => (s: Shelf) => push({ kind, name: s.name });
  const shelfAt = (kind: ShelfKind, name: string) =>
    ({ genre: genres, year: years })[kind]().find((s) => s.name === name);
  const albumAt = (key: string) => albums().find((a) => a.key === key);
  const byTrack = memo(() => new Map(albums().flatMap((a) => a.tracks.map((t) => [t.id, a] as const))));
  const trackById = memo(() => new Map(tracks().map((t) => [t.id, t] as const)));

  const allPlaylists = memo(() => [...BUILT_IN, ...c.playlists()]);
  const playlistAt = (id: string) => allPlaylists().find((pl) => pl.id === id);
  const openPlaylist = (id: string) => setRoutes([{ kind: "playlist", id }]);
  const newPlaylist = (smart: boolean) =>
    setDraft({
      smart,
      name: freshName(smart ? "New smart playlist" : "New playlist", c.playlists().map((pl) => pl.name)),
      rule: smart ? { order: "added" } : {},
      artist: "",
      genre: "",
    });
  const editPlaylist = (pl: Playlist) =>
    setDraft({ id: pl.id, smart: pl.smart !== undefined, name: pl.name, rule: pl.smart ?? {}, artist: pl.smart?.artist ?? "", genre: pl.smart?.genre ?? "" });
  const saveDraft = (d: Draft) => {
    setDraft(null);
    const pl = d.id ? c.playlists().find((x) => x.id === d.id) : undefined;
    if (pl) {
      if (pl.name !== d.name) c.rename(pl, d.name);
      if (d.smart) c.setRule(pl, d.rule);
      return;
    }
    void c.create(d.name, d.smart ? { smart: d.rule } : { tracks: [] }).then((id) => id && setOpening(id));
  };
  // A new playlist opens once the live query has it, so its page has something to show.
  const [opening, setOpening] = signal<string | null>(null);
  effect(() => {
    const id = opening();
    if (id && playlistAt(id))
      batch(() => {
        setOpening(null);
        openPlaylist(id);
      });
  });
  const deletePlaylist = (pl: Playlist) => {
    c.remove(pl);
    go("albums");
  };
  // A playlist that went away (deleted in another window, say) leaves its page.
  effect(() => {
    const r = route();
    if (r.kind === "playlist" && c.ready() && !playlistAt(r.id)) batch(() => go("albums"));
  });

  // So does an album whose songs were all deleted.
  effect(() => {
    const r = route();
    if (r.kind === "album" && docs.ready() && !albumAt(r.key)) batch(() => (routes().length > 1 ? back() : go("albums")));
  });

  // Searching shows songs from an album, genre or year page, where it would filter nothing.
  effect(() => {
    if (ws().length > 0) {
      const r = route();
      if (r.kind === "album" || r.kind === "genre" || r.kind === "year") batch(() => go("songs"));
    }
  });

  // As many columns of covers as fit beside the sidebar, and beside the artists too.
  const across = (space: number) => Math.max(1, Math.floor((space - 32 + GAP) / (TILE + GAP)));
  const cols = memo(() => across(width() * (1 - ratio())));
  const artistCols = memo(() => across(width() * (1 - ratio()) * (1 - artistRatio())));

  const counts = () => {
    if (!docs.ready()) return "Loading…";
    const n = tracks().length;
    return `${countText(albums().length, "album", "albums")}, ${countText(n, "song", "songs")}`;
  };

  // The ways in, and the playlists: lists that pick one, with the arrows to
  // move between them. Each shows where the main area is.
  const sectionRow = (i: number) => {
    const [s, name, iconName] = SECTIONS[i];
    return hstack(
      { gap: 10, align: "center", padding: [0, 8] },
      icon({ name: iconName, color: "$accent" }),
      label({
        text: () => {
          const n = p.status()?.queue.length ?? 0;
          return s === "playing" && n > 0 ? `${name} (${n})` : name;
        },
        truncate: true,
        grow: 1,
      }),
    );
  };
  const playlistRow = (i: number) => {
    const pl = () => allPlaylists()[i];
    return hstack(
      { gap: 10, align: "center", padding: [0, 8], hidden: () => pl() === undefined },
      icon({ name: () => (pl()?.smart ? "sparkles" : "list-music"), color: "$muted" }),
      label({ text: () => pl()?.name ?? "", truncate: true, grow: 1 }),
    );
  };
  const sidebar = vstack(
    { gap: 6, padding: 10 },
    textField({ search: true, placeholder: "Search", control: searchField, value: search, onChange: setSearch }),
    label({ text: "Library", size: 12, color: "$muted", weight: "bold" }),
    virtualList(
      {
        count: SECTIONS.length,
        rowHeight: SIDE_ROW,
        h: SECTIONS.length * SIDE_ROW,
        selectable: "single",
        selected: () => {
          const i = SECTIONS.findIndex(([s]) => s === section());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const s = SECTIONS[rows[0]];
          if (s) go(s[0]);
        },
      },
      sectionRow,
    ),
    label({ text: "Playlists", size: 12, color: "$muted", weight: "bold" }),
    virtualList(
      {
        count: () => allPlaylists().length,
        rowHeight: SIDE_ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const r = route();
          const i = r.kind === "playlist" ? allPlaylists().findIndex((pl) => pl.id === r.id) : -1;
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const pl = allPlaylists()[rows[0]];
          if (pl) openPlaylist(pl.id);
        },
        // Songs dragged from a table onto one of the listener's playlists join it.
        dropRows: () => allPlaylists().flatMap((pl, i) => (pl.smart ? [] : [i])),
        onDrop: (row, source) => {
          const pl = allPlaylists()[row];
          const ids = draggedTracks(source);
          if (pl && !pl.smart && ids.length > 0) c.add(pl, ids);
        },
      },
      playlistRow,
    ),
    hstack(
      { gap: 6, wrap: true },
      button({ icon: "plus", label: "New playlist", grow: 1, onClick: () => newPlaylist(false) }),
      button({ icon: "sparkles", label: "Smart", onClick: () => newPlaylist(true), grow: 1}),
    ),
    label({ text: counts, size: 12, color: "$muted" }),
  );

  const heading = () => {
    const r = route();
    switch (r.kind) {
      case "albums":
        return ws().length ? `Albums matching “${search().trim()}”` : "Albums";
      case "artists":
      case "genres":
      case "years": {
        const name = SECTIONS.find(([s]) => s === r.kind)?.[1] ?? "";
        return ws().length ? `${name} matching “${search().trim()}”` : name;
      }
      case "songs":
        return ws().length ? `Songs matching “${search().trim()}”` : "Songs";
      case "album":
      case "playlist":
      case "playing":
        return "";
      case "genre":
      case "year":
        return r.name;
    }
  };

  /** What's empty, when a view has nothing to show. */
  const emptiness = () => {
    if (!docs.ready()) return "";
    if (tracks().length === 0 && route().kind !== "playing") return "No music yet. Import some with Files.";
    switch (route().kind) {
      case "albums":
        return shownAlbums().length === 0 ? "No albums match." : "";
      case "artists":
        return shownArtists().length === 0 ? "No artists match." : "";
      case "genres":
        return shownGenres().length === 0 ? (ws().length ? "No genres match." : "No song says its genre.") : "";
      case "years":
        return shownYears().length === 0 ? (ws().length ? "No years match." : "No album says its year.") : "";
      case "songs":
        return songs().length === 0 ? "No songs match." : "";
      default:
        return "";
    }
  };

  // Rebuilt when the route changes (grids follow the number of columns themselves).
  const viewKey = () => {
    const r = route();
    if (r.kind === "playlist") {
      // A smart playlist's page queries afresh when its rule changes.
      const rule = playlistAt(r.id)?.smart;
      return `playlist:${r.id}${rule ? JSON.stringify(rule) : ""}`;
    }
    if (r.kind === "album") return `album:${r.key}`;
    if (r.kind === "genre" || r.kind === "year") return `${r.kind}:${r.name}`;
    return r.kind;
  };

  const main = vstack(
    { grow: 1 },
    hstack(
      { gap: 10, align: "center", padding: [10, 16], hidden: () => route().kind === "playlist" || route().kind === "playing" },
      button({ icon: "chevron-left", label: "Back", hidden: () => routes().length < 2, onClick: back }),
      label({ text: heading, size: 20, weight: "bold", grow: 1 }),
      button({
        icon: "columns-3",
        label: "Browser",
        class: () => (browsing() ? "on" : ""),
        hidden: () => route().kind !== "songs",
        onClick: toggleBrowser,
      }),
    ),
    label({
      text: () => p.problem() || p.status()?.error || c.problem(),
      class: "err",
      hidden: () => !(p.problem() || p.status()?.error || c.problem()),
    }),
    hstack(
      { gap: 10, align: "center", padding: [0, 16], hidden: () => c.deleted() === null },
      label({ text: () => `Deleted ${c.deleted()?.name ?? ""}.` }),
      button({ label: "Undo", onClick: c.restore }),
    ),
    listStatus({ loading: docs.loading, empty: emptiness }),
    each(
      () => [viewKey()],
      (k) => k,
      () => {
        const r = route();
        switch (r.kind) {
          case "albums":
            return albumGrid(p, c, shownAlbums, cols, openAlbum, setCoverless);
          case "album":
            return albumPage(p, c, () => albumAt(r.key), setCoverless);
          case "artists":
            return artistsPage(p, c, {
              artists: shownArtists,
              picked: artist,
              pick: setArtist,
              ratio: artistRatio,
              setRatio: setArtistRatio,
              cols: artistCols,
              open: openAlbum,
              findCover: setCoverless,
            });
          case "genres":
            return shelfList(shownGenres, openShelf("genre"));
          case "years":
            return shelfList(shownYears, openShelf("year"));
          case "genre":
          case "year":
            return albumGrid(p, c, () => shelfAt(r.kind, r.name)?.albums ?? [], cols, openAlbum, setCoverless);
          case "songs":
            return songsPage(p, c, {
              songs,
              browsing,
              columns: [
                { one: "Genre", many: "Genres", column: genreColumn, pick: setGenre },
                { one: "Artist", many: "Artists", column: artistColumn, pick: setByArtist },
                { one: "Album", many: "Albums", column: albumColumn, pick: setOnAlbum },
              ],
              ratio: browserRatio,
              setRatio: setBrowserRatio,
            });
          case "playing":
            return nowPlayingPage(p, c, (id) => trackById().get(id), (id) => byTrack().get(id), openAlbum);
          case "playlist":
            return playlistView(r.id);
        }
      },
      { grow: 1 },
    ),
  );

  /** The bar with what's playing, while it goes `at` this end of the window. */
  const playerBar = (at: PlayerPlace) =>
    each(
      () => (place() === at ? [at] : []),
      (k) => k,
      () => nowPlaying(p, c, (id) => trackById().get(id), (id) => byTrack().get(id), () => go("playing"), at, movePlayer),
    );

  return vstack(
    { grow: 1 },
    playerBar("top"),
    split({ ratio, grow: 1, onChange: setRatio }, sidebar, main),
    playerBar("bottom"),
    playlistDialog({ draft, setDraft, artists: () => artists().map((a) => a.name), genres: () => genres().map((g) => g.name), save: saveDraft }),
    coverDialog({ album: coverless, close: () => setCoverless(null), pick: (a, blob) => c.setCover(a.tracks.map((t) => t.id), blob) }),
    // audiod couldn't play them, so they go off Up Next.
    eraseDialog({ erasing: c.erasing, close: c.stopErasing, onErase: (ids) => unqueue(p, ids) }),
  );

  /** A playlist's page: its own tracks, or what a smart playlist's rule finds. */
  function playlistView(id: string) {
    const list = () => playlistAt(id);
    const edit = () => {
      const pl = list();
      if (pl) editPlaylist(pl);
    };
    const remove = () => {
      const pl = list();
      if (pl) deletePlaylist(pl);
    };
    const rule: Rule | undefined = list()?.smart;
    if (rule === undefined) {
      return playlistPage(p, c, list, () => entriesOf(list() ?? { id, name: "", tracks: [] }, trackById()), edit, remove);
    }
    // As of now: "added in the last 30 days" counts back from when the page opened.
    const found = db.live(smartQuery(rule, Date.now()));
    onCleanup(() => found.close());
    const shown = memo(() => {
      const ts = tracksOf(found());
      return rule.order === "title" ? songsOf(ts) : ts;
    });
    return smartPage(p, c, list, shown, () => describe(rule), found.ready, edit, remove);
  }
});

effect(() => setWidth(win.size().width));
