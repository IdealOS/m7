import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { Backend, FileProgress, MemoryLibrary } from "./backend.ts";
import { COLUMNS, length, libraryTitle, sorted, turned } from "./library.ts";
import type { Doc } from "./sdk-types.ts";

const NOW = Date.UTC(2026, 11, 11, 12);
const DAY = 86_400_000;

const doc = (id: string, type: string, data: Record<string, unknown>, created = NOW): Doc => ({
  id,
  type,
  created,
  updated: created,
  data,
});
const blob = (hash: string) => ({ $blob: hash });
const photo = (id: string, caption: string, daysAgo: number, more: Record<string, unknown> = {}) =>
  doc(id, "Image", {
    caption,
    blob: blob(`${id}-full`),
    thumb: blob(`${id}-thumb`),
    taken: NOW - daysAgo * DAY,
    ...more,
  });

const LIBRARY: Doc[] = [
  photo("p1", "Pier", 1),
  photo("p2", "Boat", 2, { turn: 1 }),
  photo("p3", "Gulls", 3, { display: blob("p3-display") }),
  doc("al", "Album", { name: "Coast", photos: [{ $link: "p3" }, { $link: "p1" }] }),
  doc("d1", "Document", { title: "Lease", author: "A. Landlord", pages: 12, blob: blob("d1-pdf") }, NOW - 5 * DAY),
  doc("t1", "Track", { title: "So Far", artist: "The Kettles", album: "Steam", duration: 185, audio: blob("t1-a") }),
  doc("v1", "Video", { title: "Waves", duration: 61, width: 1920, height: 1080, video: blob("v1-v") }),
  doc("n1", "TextDocument", { title: "Trip", body: "Boots" }),
  doc("td", "Todo", { title: "Pack", notes: "", checklist: [], tags: [], start: "anytime", order: 1 }),
];

// jsdom doesn't lay out: the end of a list comes into view when a test says so.
let seen: (() => void)[] = [];
beforeEach(() => {
  seen = [];
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(f: (entries: { isIntersecting: boolean }[]) => void) {
        seen.push(() => f([{ isIntersecting: true }]));
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
});

async function setup(section: string, more: Partial<Backend> = {}, library: MemoryLibrary = {}, docs = LIBRARY) {
  const memory = memoryBackend(docs, () => NOW, library);
  const backend = { ...memory, ...more };
  const user = userEvent.setup();
  render(<App backend={backend} now={() => NOW} />);
  await user.click(await screen.findByRole("button", { name: section }));
  return { backend, memory, user };
}

const names = (list: HTMLElement) =>
  within(list)
    .queryAllByRole("row")
    .flatMap((r) => within(r).queryAllByRole("img"))
    .map((i) => i.getAttribute("alt"));

describe("the photos", () => {
  it("are a grid of thumbnails, the newest first, each loaded when it's scrolled to", async () => {
    await setup("Photos");
    const grid = await screen.findByRole("grid", { name: "Photos" });
    await waitFor(() => expect(names(grid)).toEqual(["Pier", "Boat", "Gulls"]));
    const boat = within(grid).getByRole("img", { name: "Boat" });
    expect(boat).toHaveAttribute("src", "data:,p2-thumb");
    expect(boat).toHaveAttribute("loading", "lazy");
    expect(boat).toHaveStyle({ rotate: "90deg" });
  });

  it("load a page at a time", async () => {
    await setup("Photos", {}, { page: 2 });
    const grid = await screen.findByRole("grid", { name: "Photos" });
    await waitFor(() => expect(names(grid)).toEqual(["Pier", "Boat"]));
    act(() => seen.at(-1)?.());
    await waitFor(() => expect(names(grid)).toEqual(["Pier", "Boat", "Gulls"]));
  });

  it("show an icon for a thumbnail that isn't there, and try again after a sync", async () => {
    let tell: (s: { joined: boolean; busy: boolean; last?: object }) => void = () => {};
    const onSyncStatus = ((f: typeof tell) => {
      tell = f;
      return () => {};
    }) as Backend["onSyncStatus"];
    await setup("Photos", { onSyncStatus });
    const grid = await screen.findByRole("grid", { name: "Photos" });
    fireEvent.error(await within(grid).findByRole("img", { name: "Pier" }));
    expect(names(grid)).toEqual(["Boat", "Gulls"]);
    const last = { at: NOW, sent: 0, received: 0, changed: 0, skipped: 0, files: 3 };
    act(() => tell({ joined: true, busy: false, last }));
    expect(names(grid)).toEqual(["Pier", "Boat", "Gulls"]);
  });

  it("open large, using the display version where there is one, and step to the next", async () => {
    const fetchPicture = vi.fn(async () => {});
    const { user } = await setup("Photos", { fetchPicture });
    await user.click(await screen.findByRole("img", { name: "Boat" }));
    const viewer = await screen.findByRole("dialog", { name: "Boat" });
    await waitFor(() =>
      expect(within(viewer).getByRole("img", { name: "Boat" })).toHaveAttribute("src", "data:,p2-full"),
    );
    await user.keyboard("{ArrowRight}");
    const next = await screen.findByRole("dialog", { name: "Gulls" });
    await waitFor(() => expect(within(next).getByRole("img")).toHaveAttribute("src", "data:,p3-display"));
    expect(fetchPicture.mock.calls).toEqual([["p2"], ["p3"]]);
    expect(within(next).getByRole("button", { name: "Next photo", hidden: true })).toBeDisabled();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("say why one can't be shown, and try again", async () => {
    let online = false;
    const fetchPicture = async () => {
      if (!online) throw new Error("Can't reach the backup server.");
    };
    const { user } = await setup("Photos", { fetchPicture });
    await user.click(await screen.findByRole("img", { name: "Pier" }));
    const viewer = await screen.findByRole("dialog", { name: "Pier" });
    expect(await within(viewer).findByRole("alert")).toHaveTextContent("Can't reach the backup server.");
    // Its thumbnail stays meanwhile.
    expect(within(viewer).getByRole("img")).toHaveAttribute("src", "data:,p1-thumb");
    online = true;
    await user.click(within(viewer).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(within(viewer).getByRole("img")).toHaveAttribute("src", "data:,p1-full"));
    expect(within(viewer).queryByRole("alert")).toBeNull();
  });

  it("can be an album's, in its order", async () => {
    const { user } = await setup("Photos");
    await user.click(await screen.findByRole("button", { name: /Album/ }));
    await user.click(await screen.findByRole("option", { name: "Coast" }));
    const grid = screen.getByRole("grid", { name: "Photos" });
    await waitFor(() => expect(names(grid)).toEqual(["Gulls", "Pier"]));
  });
});

describe("the lists", () => {
  it("have the details that matter", async () => {
    const { user } = await setup("Music");
    const song = await screen.findByRole("row", { name: /So Far/ });
    expect(
      within(song)
        .getAllByRole("gridcell")
        .map((c) => c.textContent),
    ).toEqual(["The Kettles", "Steam", "3:05"]);
    await user.click(screen.getByRole("button", { name: "Documents" }));
    const lease = await screen.findByRole("row", { name: /Lease/ });
    expect(within(lease).getByText("A. Landlord")).toBeInTheDocument();
    expect(within(lease).getByText("12")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Everything" }));
    // The heading, and the library's own: no notes or to-dos.
    expect(await screen.findAllByRole("row")).toHaveLength(8);
    expect(screen.queryByText("Trip")).toBeNull();
  });

  it("are sorted by a column's heading, all of them and not only the page that's loaded", async () => {
    const { user, memory } = await setup("Everything", {}, { page: 3 });
    const titles = () =>
      screen
        .getAllByRole("rowheader")
        .map((c) => c.textContent)
        .filter(Boolean);
    await waitFor(() => expect(titles()).toHaveLength(3));
    const heading = (name: string) => screen.getByRole("columnheader", { name });
    expect(heading("Added")).toHaveAttribute("aria-sort", "descending");
    await user.click(heading("Name"));
    const byName = ["Boat", "Coast", "Gulls", "Lease", "Pier", "So Far", "Waves"];
    await waitFor(() => expect(titles()).toEqual(byName));
    expect(heading("Name")).toHaveAttribute("aria-sort", "ascending");
    await user.click(heading("Name"));
    await waitFor(() => expect(titles()).toEqual(byName.toReversed()));
    await user.click(heading("Kind"));
    // Album, PDF, photos, song, video.
    await waitFor(() =>
      expect(titles().filter((t) => !/Boat|Gulls|Pier/.test(t ?? ""))).toEqual(["Coast", "Lease", "So Far", "Waves"]),
    );
    await user.click(heading("Added"));
    await waitFor(() => expect(titles()[0]).toBe("Lease"));
    // What a search finds is in that order too, and so is what syncs in.
    await user.click(heading("Name"));
    await user.type(screen.getByRole("searchbox"), "p");
    await user.clear(screen.getByRole("searchbox"));
    act(() => memory.receive("v1", { title: "Ant" }));
    await waitFor(() => expect(titles()[0]).toBe("Ant"));
  });

  it("are searched as you type", async () => {
    const { user } = await setup("Everything");
    await screen.findByRole("row", { name: /Lease/ });
    const box = screen.getByRole("searchbox", { name: "Search everything" });
    await user.type(box, "kett");
    await waitFor(() => expect(screen.getAllByRole("row")).toHaveLength(2));
    expect(screen.getByRole("row", { name: /So Far/ })).toBeInTheDocument();
    await user.type(box, "x");
    expect(await screen.findByText("Nothing found.")).toBeInTheDocument();
    await user.clear(box);
    expect(await screen.findByRole("row", { name: /Lease/ })).toBeInTheDocument();
  });

  it("drop the answer to an earlier search that comes late", async () => {
    const { user } = await setup("Everything", {
      searchLibrary: async (_, text) => {
        await new Promise((go) => setTimeout(go, text === "a" ? 60 : 5));
        return LIBRARY.filter((d) => d.id === (text === "a" ? "d1" : "t1"));
      },
    });
    await user.type(screen.getByRole("searchbox"), "ab");
    await screen.findByRole("row", { name: /So Far/ });
    await act(() => new Promise((go) => setTimeout(go, 80)));
    expect(screen.queryByRole("row", { name: /Lease/ })).toBeNull();
  });

  it("open a file in its Mac app or the Finder, showing how far it has got and what went wrong", async () => {
    let tell: (p: FileProgress) => void = () => {};
    let finish: (e?: Error) => void = () => {};
    const openFile = vi.fn(() => new Promise<void>((done, fail) => (finish = (e?: Error) => (e ? fail(e) : done()))));
    const onFileProgress = (f: (p: FileProgress) => void) => {
      tell = f;
      return () => {};
    };
    const { user } = await setup("Videos", { openFile, onFileProgress });
    await user.click(await screen.findByRole("row", { name: /Waves/ }));
    const panel = screen.getByRole("complementary", { name: "Waves" });
    expect(within(panel).getByText("1920 × 1080")).toBeInTheDocument();
    await user.click(within(panel).getByRole("button", { name: "Open" }));
    expect(within(panel).getByRole("button", { name: "Open" })).toBeDisabled();
    act(() => tell({ id: "v1", done: 25, total: 100 }));
    expect(within(panel).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "25");
    await act(async () => finish(new Error("This file isn't on the backup server yet.")));
    expect(within(panel).queryByRole("progressbar")).toBeNull();
    expect(within(panel).getByRole("alert")).toHaveTextContent("isn't on the backup server yet");
    await user.click(within(panel).getByRole("button", { name: "Show in Finder" }));
    expect(openFile.mock.calls).toEqual([
      ["v1", false],
      ["v1", true],
    ]);
    expect(within(panel).queryByRole("alert")).toBeNull();
    await act(async () => finish());
  });

  it("follow what sync brings in", async () => {
    const { memory } = await setup("Everything");
    await screen.findByRole("row", { name: /Lease/ });
    act(() => memory.receive("d1", { title: "New lease" }));
    expect(await screen.findByRole("row", { name: /New lease/ })).toBeInTheDocument();
  });
});

describe("a query", () => {
  const answer: MemoryLibrary["answer"] = (sql) => {
    if (!sql.startsWith("SELECT")) throw new Error("A query can only read: start it with SELECT.");
    return {
      columns: ["id", "title", "n"],
      rows: [
        ["d1", "Lease", 12],
        ["p1", "Pier", null],
        ["n1", "Trip", 1],
      ],
      truncated: false,
    };
  };
  const views = [{ name: "tracks", columns: ["id", "title"] }];

  it("shows its answer in a table, whose documents open in the library", async () => {
    const { user } = await setup("Query", {}, { answer, views });
    expect(await screen.findByText("id, title")).toBeInTheDocument();
    await user.type(screen.getByRole("textbox", { name: "SQL" }), "SELECT 1{Meta>}{Enter}{/Meta}");
    const table = await screen.findByRole("table");
    expect(
      within(table)
        .getAllByRole("columnheader")
        .map((c) => c.textContent),
    ).toEqual(["title", "n"]);
    expect(screen.getByText("3 rows")).toBeInTheDocument();
    await user.click(within(table).getByRole("button", { name: "Lease" }));
    expect(await screen.findByRole("complementary", { name: "Lease" })).toBeInTheDocument();
    // The query and its answer are still there after.
    await user.click(screen.getByRole("button", { name: "Query" }));
    await user.click(screen.getByRole("button", { name: "Pier" }));
    expect(await screen.findByRole("dialog", { name: "Pier" })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await user.click(await screen.findByRole("button", { name: "Query" }));
    await user.click(screen.getByRole("button", { name: "Trip" }));
    expect(await screen.findByRole("textbox", { name: "Title" })).toHaveValue("Trip");
  });

  it("says plainly what's wrong with it", async () => {
    const { user } = await setup("Query", {}, { answer, views });
    await user.type(screen.getByRole("textbox", { name: "SQL" }), "DROP TABLE x");
    await user.click(screen.getByRole("button", { name: "Run" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("A query can only read");
  });

  it("can start from an example", async () => {
    const { user } = await setup("Query", {}, { answer, views });
    await user.click(screen.getByRole("button", { name: "Longest PDFs" }));
    expect(await screen.findByRole("table")).toBeInTheDocument();
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "SQL" }).value).toContain("FROM pdfs");
  });
});

it("has no library where the app doesn't sync one", async () => {
  render(<App backend={{ ...memoryBackend(), types: async () => ["Todo", "Project", "Area"] }} now={() => NOW} />);
  await screen.findByRole("button", { name: /Inbox/ });
  expect(screen.queryByRole("button", { name: "Photos" })).toBeNull();
});

it("names lengths, titles and turns", () => {
  expect([length(5), length(185), length(3729), length(undefined)]).toEqual(["0:05", "3:05", "1:02:09", ""]);
  expect(libraryTitle(doc("x", "Document", { title: " " }))).toBe("Untitled pdf");
  expect(turned(doc("x", "Image", { turn: 3 }))).toBe(270);
});

describe("the library on a phone", () => {
  const phone = async (section: string, more: Partial<Backend> = {}) => {
    const wide = window.matchMedia;
    vi.spyOn(window, "matchMedia").mockImplementation((q) => Object.assign(wide(q), { matches: true }));
    const user = userEvent.setup();
    const backend = { ...memoryBackend(LIBRARY, () => NOW), ...more };
    render(<App backend={backend} now={() => NOW} />);
    await user.click(await screen.findByRole("button", { name: "Lists" }));
    await user.click(await screen.findByRole("button", { name: section }));
    return { user };
  };
  afterEach(() => vi.restoreAllMocks());

  it("is a list of rows, which what's picked covers", async () => {
    const { user } = await phone("Music");
    const list = await screen.findByRole("grid", { name: "Music" });
    expect(screen.queryByRole("navigation", { name: "Lists" })).toBeNull();
    const row = await within(list).findByRole("row", { name: "So Far" });
    expect(row).toHaveTextContent("The Kettles · Steam · 3:05");
    await user.click(row);
    expect(screen.getByRole("complementary", { name: "So Far" })).toBeVisible();
    expect(list.closest("[inert]")).not.toBeNull();
    await user.click(screen.getByRole("button", { name: "Music" }));
    expect(screen.queryByRole("complementary")).toBeNull();
    expect(list.closest("[inert]")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Lists" }));
    expect(screen.getByRole("navigation", { name: "Lists" })).toBeVisible();
    expect(screen.queryByRole("grid", { name: "Music" })).toBeNull();
  });

  it("opens a file, and has no Finder to show it in", async () => {
    const openFile = vi.fn(async () => {});
    const { user } = await phone("Documents", { openFile });
    await user.click(await screen.findByRole("row", { name: "Lease" }));
    expect(screen.queryByRole("button", { name: "Show in Finder" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Open" }));
    expect(openFile).toHaveBeenCalledWith("d1", false);
  });

  it("goes to the photo beside with a swipe, but not with a tap or a scroll", async () => {
    const { user } = await phone("Photos");
    await user.click(await screen.findByRole("img", { name: "Boat" }));
    const swipe = async (name: string, x: number, y = 0) => {
      const photo = within(await screen.findByRole("dialog", { name })).getByRole("img");
      const finger = { pointerId: 1, pointerType: "touch", isPrimary: true };
      fireEvent.pointerDown(photo, { ...finger, clientX: 200, clientY: 200 });
      fireEvent.pointerUp(photo, { ...finger, clientX: 200 + x, clientY: 200 + y });
    };
    await swipe("Boat", 10);
    await swipe("Boat", -60, 90);
    await swipe("Boat", -80, 10);
    await swipe("Gulls", 80);
    await swipe("Boat", 80);
    expect(await screen.findByRole("dialog", { name: "Pier" })).toBeVisible();
  });

  it("has the query, one screen under the lists", async () => {
    const { user } = await phone("Query");
    expect(await screen.findByRole("textbox", { name: "SQL" })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "Lists" }));
    expect(screen.queryByRole("textbox", { name: "SQL" })).toBeNull();
  });
});

describe("sorting", () => {
  const column = (section: "documents" | "music", name: string) => {
    const found = COLUMNS[section].find((c) => c.name === name);
    if (!found) throw new Error(`no column ${name}`);
    return found;
  };
  const pdf = (id: string, data: Record<string, unknown>) => doc(id, "Document", data);
  const ids = (docs: Doc[]) => docs.map((d) => d.id).join(" ");

  it("goes by what numbers say, not how they're spelled, with what has none last", () => {
    const docs = [pdf("a", { pages: 100 }), pdf("b", {}), pdf("c", { pages: 9 })];
    expect(ids(sorted(docs, { column: column("documents", "Pages"), descending: false }))).toBe("c a b");
    expect(ids(sorted(docs, { column: column("documents", "Pages"), descending: true }))).toBe("a c b");
  });

  it("goes by words whatever their case, and keeps the order of those that are the same", () => {
    const docs = [
      pdf("a", { author: "bo" }),
      pdf("b", { author: "Al 10" }),
      pdf("c", { author: "al 2" }),
      pdf("d", { author: "Bo" }),
    ];
    expect(ids(sorted(docs, { column: column("documents", "Author"), descending: false }))).toBe("c b a d");
    expect(ids(sorted(docs, { column: column("documents", "Author"), descending: true }))).toBe("a d b c");
  });
});
