import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import { deviceName } from "./device.ts";
import type { Doc } from "./sdk-types.ts";
import { syncLine } from "./hooks.ts";

// 2026-12-11, midday UTC.
const NOW = Date.UTC(2026, 11, 11, 12);
const now = () => NOW;

const todo = (id: string, data: Record<string, unknown>): Doc => ({
  id,
  type: "Todo",
  created: NOW,
  updated: NOW,
  data: { notes: "", checklist: [], tags: [], start: "anytime", order: 1, ...data },
});

function setup(seed: Doc[] = []) {
  const backend = memoryBackend(seed, now);
  const user = userEvent.setup();
  render(<App backend={backend} now={now} />);
  return { backend, user };
}

describe("the To-Do window", () => {
  it("adds a to-do on top of the list", async () => {
    const { user } = setup([
      todo("a", { title: "Old", start: "inbox" }),
      todo("b", { title: "Older", start: "inbox" }),
    ]);
    const field = await screen.findByRole("textbox", { name: "New to-do" });
    const first = () => within(screen.getAllByRole("row")[0]).getByRole("checkbox");
    await user.type(field, "New{Enter}");
    await waitFor(() => expect(first()).toHaveAccessibleName("Done: New"));
    await waitFor(() => expect(field).toHaveValue(""));
    await user.type(field, "Newer{Enter}");
    await waitFor(() => expect(first()).toHaveAccessibleName("Done: Newer"));
  });

  it("adds a to-do to the Inbox, with its #tags", async () => {
    const { backend, user } = setup();
    await user.type(await screen.findByRole("textbox", { name: "New to-do" }), "Buy milk #errand{Enter}");
    const list = screen.getByRole("grid", { name: "Inbox" });
    expect(await within(list).findByText("Buy milk")).toBeInTheDocument();
    expect(within(list).getByText("#errand")).toBeInTheDocument();
    const [doc] = await backend.docs();
    expect(doc.data).toMatchObject({ title: "Buy milk", tags: ["errand"], start: "inbox" });
    // The new to-do is open in the detail panel.
    expect(screen.getByRole("textbox", { name: "Title" })).toHaveValue("Buy milk");
  });

  it("shows Today's to-dos, and completes one where it is", async () => {
    const { backend, user } = setup([
      todo("a", { title: "Water plants", when: "2026-12-11" }),
      todo("b", { title: "Later thing", when: "2026-12-20" }),
    ]);
    await user.click(await screen.findByRole("button", { name: /Today/ }));
    const list = screen.getByRole("grid", { name: "Today" });
    expect(within(list).getByText("Water plants")).toBeInTheDocument();
    expect(within(list).queryByText("Later thing")).toBeNull();
    await user.click(within(list).getByRole("checkbox", { name: "Done: Water plants" }));
    await waitFor(async () => expect((await backend.docs()).find((d) => d.id === "a")?.data.completed).toBe(NOW));
    // Still listed, so a slip can be undone.
    expect(within(list).getByRole("checkbox", { name: "Done: Water plants" })).toBeChecked();
  });

  it("keeps a completed to-do in its list across views, and logs it when the day ends", async () => {
    let time = NOW;
    const clock = () => time;
    const user = userEvent.setup();
    render(
      <App backend={memoryBackend([todo("a", { title: "Water plants", when: "2026-12-11" })], clock)} now={clock} />,
    );
    const open = (name: RegExp) => user.click(screen.getByRole("button", { name }));
    await open(/Today/);
    await user.click(await screen.findByRole("checkbox", { name: "Done: Water plants" }));
    await waitFor(() => expect(screen.getByRole("checkbox", { name: "Done: Water plants" })).toBeChecked());

    // Not logged yet, and still in Today after looking elsewhere.
    await open(/Logbook/);
    expect(screen.queryByText("Water plants")).toBeNull();
    await open(/Today/);
    expect(screen.getByRole("checkbox", { name: "Done: Water plants" })).toBeChecked();

    // The next day, with the window left open, it has moved to the Logbook.
    time = NOW + 24 * 60 * 60 * 1000;
    act(() => void window.dispatchEvent(new Event("focus")));
    expect(screen.queryByText("Water plants")).toBeNull();
    await open(/Logbook/);
    expect(screen.getByText("Water plants")).toBeInTheDocument();
  });

  it("shows what was completed earlier today when the app is opened again", async () => {
    const { user } = setup([
      todo("a", { title: "Done this morning", start: "inbox", completed: NOW - 60_000 }),
      todo("b", { title: "Done yesterday", start: "inbox", completed: NOW - 24 * 60 * 60 * 1000 }),
    ]);
    expect(await screen.findByRole("checkbox", { name: "Done: Done this morning" })).toBeChecked();
    expect(screen.queryByText("Done yesterday")).toBeNull();
    await user.click(screen.getByRole("button", { name: /Logbook/ }));
    expect(screen.getByText("Done yesterday")).toBeInTheDocument();
    expect(screen.queryByText("Done this morning")).toBeNull();
  });

  it("edits and deletes a to-do in the detail panel", async () => {
    const { backend, user } = setup([todo("a", { title: "Call mom", start: "inbox" })]);
    await user.click(await screen.findByText("Call mom"));
    const title = screen.getByRole("textbox", { name: "Title" });
    await user.clear(title);
    await user.type(title, "Call Mom back{Enter}");
    await user.type(screen.getByRole("textbox", { name: "When" }), "tomorrow{Enter}");
    await waitFor(async () =>
      expect((await backend.docs())[0].data).toMatchObject({
        title: "Call Mom back",
        when: "2026-12-12",
        start: "anytime",
      }),
    );
    await user.type(screen.getByRole("textbox", { name: "Deadline" }), "blorp{Enter}");
    expect(screen.getByText(/Not a day I know/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Delete To-Do" }));
    await waitFor(async () => expect(await backend.docs()).toHaveLength(0));
  });

  it("marks a to-do done, and not done, in the detail panel", async () => {
    const { backend, user } = setup([todo("a", { title: "Fix the tap", start: "inbox" })]);
    await user.click(await screen.findByText("Fix the tap"));
    const panel = within(screen.getByRole("complementary", { name: "To-do" }));
    const completed = async () => (await backend.docs()).find((d) => d.id === "a")?.data.completed;
    await user.click(panel.getByRole("checkbox", { name: "Done" }));
    await waitFor(async () => expect(await completed()).toEqual(expect.any(Number)));
    expect(screen.getByRole("checkbox", { name: "Done: Fix the tap" })).toBeChecked();
    await user.click(panel.getByRole("checkbox", { name: "Done" }));
    await waitFor(async () => expect(await completed()).toBeUndefined());
  });

  it("joins the vault from the sync bar", async () => {
    const { user } = setup();
    expect(await screen.findByText(/hasn't joined your vault/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Join your vault…" }));
    const dialog = screen.getByRole("dialog");
    const server = within(dialog).getByRole("textbox", { name: "Backup server" });
    await user.clear(server);
    await user.type(server, "http://plain.example");
    await user.type(within(dialog).getByRole("textbox", { name: "Invite code" }), "ABCD");
    await user.type(within(dialog).getByRole("textbox", { name: /Recovery code/ }), "words");
    await user.click(within(dialog).getByRole("button", { name: "Join" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("must start with https://");
    await user.clear(server);
    await user.type(server, "https://backup.example");
    await user.click(within(dialog).getByRole("button", { name: "Join" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});

describe("tags and searching", () => {
  const seed = [
    todo("a", { title: "Fix the tap", tags: ["home"], start: "inbox" }),
    todo("b", { title: "Book flights", tags: ["travel"], when: "2026-12-20" }),
    todo("c", { title: "Paint the door", tags: ["home"], start: "someday" }),
    todo("d", { title: "Sweep the yard", tags: ["home"], completed: NOW - 864e5 }),
  ];
  const titles = () => screen.getAllByRole("checkbox").map((c) => c.getAttribute("aria-label"));

  it("lists every to-do with a tag, whichever list it's in, then goes back to the list", async () => {
    const { user } = setup(seed);
    await user.click(await screen.findByRole("button", { name: /Any tag/ }));
    await user.click(screen.getByRole("option", { name: "home" }));
    expect(screen.getByRole("heading", { name: "Search" })).toBeVisible();
    expect(titles()).toEqual(["Done: Fix the tap", "Done: Paint the door", "Done: Sweep the yard"]);
    await user.type(screen.getByRole("searchbox", { name: "Search to-dos" }), "door");
    expect(titles()).toEqual(["Done: Paint the door"]);
    await user.click(screen.getByRole("button", { name: /Inbox/ }));
    expect(titles()).toEqual(["Done: Fix the tap"]);
    await user.type(screen.getByRole("searchbox", { name: "Search to-dos" }), "#travel");
    expect(titles()).toEqual(["Done: Book flights"]);
  });

  it("suggests the tags there are for a to-do, and takes a new one", async () => {
    const { backend, user } = setup(seed);
    const tags = async () => (await backend.docs()).find((d) => d.id === "a")?.data.tags;
    await user.click(await screen.findByText("Fix the tap"));
    const field = screen.getByRole("combobox", { name: "Add a tag" });
    await user.type(field, "x");
    expect(screen.queryByRole("option")).toBeNull();
    await user.keyboard("{Backspace}#TR");
    await user.click(await screen.findByRole("option", { name: "travel" }));
    await waitFor(async () => expect(await tags()).toEqual(["home", "travel"]));
    await user.type(field, "#urgent{Enter}");
    await waitFor(async () => expect(await tags()).toEqual(["home", "travel", "urgent"]));
    await user.click(screen.getAllByRole("button", { name: /^Remove/ })[0]);
    await waitFor(async () => expect(await tags()).toEqual(["travel", "urgent"]));
  });
});

describe("the sidebar", () => {
  it("has the lists, the projects and the areas under Tasks", async () => {
    const doc = (type: string, id: string, data: Record<string, unknown>): Doc => ({
      id,
      type,
      created: NOW,
      updated: NOW,
      data: { notes: "", order: 1, ...data },
    });
    const { user } = setup([
      doc("Area", "h", { title: "Home" }),
      doc("Project", "p", { title: "Taxes" }),
      doc("Project", "q", { title: "Spring garden", area: { $link: "h" } }),
    ]);
    const tasks = within(await screen.findByRole("region", { name: "Tasks" }));
    await tasks.findByRole("button", { name: "Taxes" });
    expect(tasks.getAllByRole("button").map((b) => b.textContent?.trim())).toEqual([
      ...["Inbox", "Today", "Upcoming", "Anytime", "Someday", "Logbook"],
      ...["Taxes", "Home", "Spring garden", "New Project"],
    ]);
    await user.click(tasks.getByRole("button", { name: "Home" }));
    expect(screen.getByRole("heading", { name: "Home" })).toBeVisible();
    expect(tasks.getByRole("button", { name: "Home" })).toHaveAttribute("aria-current", "page");
  });
});

describe("a new to-do while searching", () => {
  const seed = [
    todo("a", { title: "Fix the tap", tags: ["home"], start: "someday" }),
    todo("b", { title: "Book flights", tags: ["travel"] }),
  ];
  const entry = () => screen.queryByRole("textbox", { name: "New to-do" });
  const made = async (backend: ReturnType<typeof setup>["backend"], title: string) =>
    (await backend.docs()).find((d) => d.data.title === title)?.data;

  it("gets the tag picked, and goes to the Inbox", async () => {
    const { backend, user } = setup(seed);
    await user.click(await screen.findByRole("button", { name: /Any tag/ }));
    await user.click(screen.getByRole("option", { name: "home" }));
    await user.keyboard("{Meta>}n{/Meta}");
    expect(entry()).toHaveFocus();
    expect(entry()).toHaveAttribute("placeholder", "New To-Do with #home");
    await user.keyboard("Paint the door #urgent{Enter}");
    await waitFor(async () =>
      expect(await made(backend, "Paint the door")).toMatchObject({ tags: ["home", "urgent"], start: "inbox" }),
    );
    expect(screen.getByRole("checkbox", { name: "Done: Paint the door" })).toBeInTheDocument();
  });

  it("gets a tag that was typed, with or without its #", async () => {
    const { backend, user } = setup(seed);
    const box = await screen.findByRole("searchbox", { name: "Search to-dos" });
    for (const [typed, title] of [
      ["#travel", "Pack"],
      ["Travel", "Find the passport"],
    ]) {
      await user.clear(box);
      await user.type(box, typed);
      await user.keyboard(`{Meta>}n{/Meta}${title}{Enter}`);
      await waitFor(async () => expect((await made(backend, title))?.tags).toEqual(["travel"]));
    }
  });

  it("leaves a search for words, which says nothing of a new one", async () => {
    const { user } = setup(seed);
    const box = await screen.findByRole("searchbox", { name: "Search to-dos" });
    await user.type(box, "flights");
    expect(entry()).toBeNull();
    await user.keyboard("{Meta>}n{/Meta}");
    expect(entry()).toHaveFocus();
    expect(box).toHaveValue("");
  });

  it("keeps what was being typed in another to-do", async () => {
    const { backend, user } = setup(seed);
    await user.click(await screen.findByRole("button", { name: /Logbook/ }));
    await user.type(screen.getByRole("searchbox", { name: "Search to-dos" }), "tap");
    await user.click(screen.getByText("Fix the tap"));
    await user.type(screen.getByRole("textbox", { name: "Title" }), " today{Meta>}n{/Meta}");
    expect(screen.getByRole("heading", { name: "Inbox" })).toBeVisible();
    await waitFor(async () => expect(await made(backend, "Fix the tap today")).toBeDefined());
  });
});

describe("a to-do's title", () => {
  it("is one line however it's typed, and Enter saves it", async () => {
    const { backend, user } = setup([todo("a", { title: "Fix the tap", start: "inbox" })]);
    await user.click(await screen.findByText("Fix the tap"));
    const field = screen.getByRole("textbox", { name: "Title" });
    const title = async () => (await backend.docs()).find((d) => d.id === "a")?.data.title;
    await user.type(field, " in the kitchen{Enter}");
    await waitFor(async () => expect(await title()).toBe("Fix the tap in the kitchen"));
    expect(field).toHaveValue("Fix the tap in the kitchen");
    await user.clear(field);
    await user.paste("Fix the tap\n  and the sink");
    await user.keyboard("{Enter}");
    await waitFor(async () => expect(await title()).toBe("Fix the tap and the sink"));
  });
});

describe("a to-do's day", () => {
  const open = async () => {
    const all = setup([todo("a", { title: "Fix the tap", start: "inbox" })]);
    await all.user.click(await screen.findByText("Fix the tap"));
    const data = async () => (await all.backend.docs()).find((d) => d.id === "a")?.data;
    const menu = () => all.user.click(screen.getByRole("button", { name: /Pick a day/ }));
    return { ...all, data, menu };
  };

  // NOW is a Friday.
  it.each([
    ["Today", "2026-12-11"],
    ["Tomorrow", "2026-12-12"],
    [/Next week/, "2026-12-14"],
  ])("can be picked from the menu: %s", async (name, day) => {
    const { user, data, menu } = await open();
    await menu();
    await user.click(screen.getByRole("option", { name }));
    await waitFor(async () => expect((await data())?.when).toBe(day));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("can be picked from the calendar, put off and taken off", async () => {
    const { user, data, menu } = await open();
    await menu();
    await user.click(screen.getByRole("button", { name: /December 23, 2026/ }));
    await waitFor(async () => expect((await data())?.when).toBe("2026-12-23"));
    await menu();
    await user.click(screen.getByRole("option", { name: "Someday" }));
    await waitFor(async () => expect((await data())?.start).toBe("someday"));
    await menu();
    await user.click(screen.getByRole("option", { name: "No day" }));
    await waitFor(async () => expect((await data())?.start).toBe("anytime"));
  });

  it("opens on what's picked", async () => {
    const { user, data, menu } = await open();
    const picked = () => screen.queryAllByRole("option", { selected: true }).map((o) => o.textContent?.trim());
    const pick = async (name: string) => user.click(screen.getByRole("option", { name }));
    await menu();
    await pick("Tomorrow");
    await waitFor(async () => expect((await data())?.when).toBe("2026-12-12"));
    await menu();
    expect(picked()).toEqual(["Tomorrow"]);
    expect(screen.getByRole("option", { name: "Tomorrow" })).toHaveFocus();
    // Picked again, it stays.
    await pick("Tomorrow");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect((await data())?.when).toBe("2026-12-12");
    await menu();
    await pick("Someday");
    await waitFor(async () => expect((await data())?.start).toBe("someday"));
    await menu();
    expect(picked()).toEqual(["Someday"]);
    expect(screen.getByRole("option", { name: "Someday" })).toHaveFocus();
    // A day that only the calendar has.
    await user.click(screen.getByRole("button", { name: /December 23, 2026/ }));
    await waitFor(async () => expect((await data())?.when).toBe("2026-12-23"));
    await menu();
    expect(picked()).toEqual([]);
    expect(screen.getByRole("button", { name: /December 23, 2026/ })).toHaveFocus();
  });

  it("takes the place of something typed that isn't a day", async () => {
    const { user, data, menu } = await open();
    const field = screen.getByRole("textbox", { name: "When" });
    await user.type(field, "blah{Enter}");
    expect(screen.getByText(/Not a day I know/)).toBeVisible();
    await menu();
    await user.click(screen.getByRole("option", { name: "Today" }));
    await waitFor(async () => expect((await data())?.when).toBe("2026-12-11"));
    expect(screen.queryByText(/Not a day I know/)).toBeNull();
    expect(field).not.toHaveValue("blah");
  });
});

describe("the mark of a to-do for today", () => {
  it("is on those scheduled for today or left from before, in every list", async () => {
    const { user } = setup([
      todo("a", { title: "Water plants", when: "2026-12-11" }),
      todo("b", { title: "Call mom", when: "2026-12-09" }),
      todo("c", { title: "Pay the bill", deadline: "2026-12-11" }),
      todo("d", { title: "Book flights", when: "2026-12-20" }),
      todo("e", { title: "Fix the tap" }),
    ]);
    const marked = () =>
      screen
        .getAllByRole("row")
        .filter((r) => within(r).queryByRole("img", { name: "Today" }))
        .map((r) => within(r).getByRole("checkbox").getAttribute("aria-label"));
    await user.click(await screen.findByRole("button", { name: /^Today/ }));
    expect(screen.getAllByRole("row")).toHaveLength(3);
    expect(marked().sort()).toEqual(["Done: Call mom", "Done: Water plants"]);
    await user.click(screen.getByRole("button", { name: /^Anytime/ }));
    expect(marked().sort()).toEqual(["Done: Call mom", "Done: Water plants"]);
  });
});

describe("moving a to-do in its list", () => {
  const seed = [
    todo("a", { title: "First", order: 1 }),
    todo("b", { title: "Second", order: 2 }),
    todo("c", { title: "Third", order: 3, when: "2026-12-20" }),
    todo("d", { title: "Fourth", order: 4 }),
  ];
  const names = () =>
    screen.getAllByRole("row").map((r) => within(r).getByRole("checkbox").getAttribute("aria-label")?.slice(6));
  const list = async (name: RegExp) => {
    const all = setup(seed);
    await all.user.click(await screen.findByRole("button", { name }));
    return all;
  };

  it("goes by Option and an arrow, and stays at the ends", async () => {
    const { backend, user } = await list(/^Anytime/);
    expect(names()).toEqual(["First", "Second", "Fourth"]);
    await user.click(screen.getByText("First"));
    act(() => screen.getAllByRole("row")[0].focus());
    await user.keyboard("{Alt>}{ArrowUp}{/Alt}");
    expect(names()).toEqual(["First", "Second", "Fourth"]);
    await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
    await waitFor(() => expect(names()).toEqual(["Second", "First", "Fourth"]));
    // Saved as an order between its neighbours'.
    const order = async () => (await backend.docs()).find((d) => d.id === "a")?.data.order;
    await waitFor(async () => expect(await order()).toBe(3));
  });

  it("isn't for a list with an order of its own, nor for what a search found", async () => {
    const { user } = await list(/^Anytime/);
    const movable = () => screen.getAllByRole("row").filter((r) => r.classList.contains("movable")).length;
    expect(movable()).toBe(3);
    await user.type(screen.getByRole("searchbox", { name: "Search to-dos" }), "first");
    await waitFor(() => expect(screen.getAllByRole("row")).toHaveLength(1));
    expect(movable()).toBe(0);
    await user.click(screen.getByRole("button", { name: /^Upcoming/ }));
    expect(screen.getByText("Third")).toBeVisible();
    expect(movable()).toBe(0);
  });

  it("puts it back, and says why, when it can't be saved", async () => {
    const { backend, user } = await list(/^Anytime/);
    vi.spyOn(backend, "update").mockRejectedValue(new Error("the disk is full"));
    await user.click(screen.getByText("First"));
    act(() => screen.getAllByRole("row")[0].focus());
    await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
    expect(await screen.findByText(/the disk is full/)).toBeVisible();
    await waitFor(() => expect(names()).toEqual(["First", "Second", "Fourth"]));
  });
});

describe("tags in capitals", () => {
  it("are the same tag in lower case, and are kept that way once changed", async () => {
    const { backend, user } = setup([
      todo("a", { title: "Fix the tap", tags: ["Home"], start: "inbox" }),
      todo("b", { title: "Paint the door", tags: ["home"] }),
    ]);
    await user.click(await screen.findByRole("button", { name: /Any tag/ }));
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["Any tag", "home"]);
    await user.click(screen.getByRole("option", { name: "home" }));
    expect(screen.getAllByRole("checkbox")).toHaveLength(2);
    await user.click(screen.getByText("Fix the tap"));
    const tags = async () => (await backend.docs()).find((d) => d.id === "a")?.data.tags;
    const field = screen.getByRole("combobox", { name: "Add a tag" });
    await user.type(field, "HOME{Enter}");
    expect(await tags()).toEqual(["Home"]);
    await user.type(field, "Urgent{Enter}");
    await waitFor(async () => expect(await tags()).toEqual(["home", "urgent"]));
  });
});

describe("on a phone", () => {
  const phone = (seed: Doc[]) => {
    const wide = window.matchMedia;
    vi.spyOn(window, "matchMedia").mockImplementation((q) => Object.assign(wide(q), { matches: true }));
    return setup(seed);
  };
  afterEach(() => vi.restoreAllMocks());

  it("shows the lists or a list, not both", async () => {
    const { user } = phone([todo("a", { title: "Water plants", when: "2026-12-11" })]);
    expect(await screen.findByRole("heading", { name: "Inbox" })).toBeVisible();
    expect(screen.queryByRole("navigation", { name: "Lists" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Lists" }));
    expect(screen.queryByRole("grid")).toBeNull();
    await user.click(screen.getByRole("button", { name: /Today/ }));
    expect(screen.queryByRole("navigation", { name: "Lists" })).toBeNull();
    expect(screen.getByText("Water plants")).toBeVisible();
  });

  it("leaves the vault, asking again if something would be lost", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (iPhone; CPU iPhone OS 18_7)");
    const { backend, user } = phone([todo("a", { title: "Water plants", start: "inbox" })]);
    await user.click(await screen.findByRole("button", { name: "Lists" }));
    const open = { name: "Leave Your Vault…" };
    expect(screen.queryByRole("button", open)).toBeNull();
    await act(() => backend.join({ server: "https://backup.example", invite: "", recoveryCode: "", name: "" }));

    await user.click(await screen.findByRole("button", open));
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await backend.docs()).toHaveLength(1);

    const leave = vi.spyOn(backend, "leave").mockRejectedValueOnce("can't reach the server.");
    await user.click(screen.getByRole("button", open));
    await user.click(screen.getByRole("button", { name: "Leave Vault" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("can't reach the server.");
    await user.click(screen.getByRole("button", { name: "Leave Anyway" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(leave.mock.calls).toEqual([[false], [true]]);
    expect(await backend.docs()).toHaveLength(0);
    expect(screen.queryByRole("button", open)).toBeNull();
  });

  it("opens a to-do over its list, and saves what was typed on the way back", async () => {
    const { backend, user } = phone([todo("a", { title: "Call mom", start: "inbox" })]);
    await user.click(await screen.findByText("Call mom"));
    expect(screen.getByRole("main")).toHaveAttribute("inert");
    await user.type(screen.getByRole("textbox", { name: "Notes" }), "after six");
    await user.click(screen.getByRole("button", { name: "Inbox" }));
    expect(screen.queryByRole("complementary", { name: "To-do" })).toBeNull();
    await waitFor(async () => expect((await backend.docs())[0].data.notes).toBe("after six"));
  });

  it("has a to-do's tags just below its notes", async () => {
    const { user } = phone([todo("a", { title: "Call mom", start: "inbox", tags: ["home"] })]);
    await user.click(await screen.findByText("Call mom"));
    const names = [...document.querySelectorAll(".detail .field")].map(
      (f) => f.querySelector("label, .field-name, .react-aria-Label")?.textContent,
    );
    expect(names).toEqual(["Title", "Notes", "Tags", "When", "Deadline", "Project"]);
  });

  /** A finger from `x`, 200 pixels down, `by` pixels across and `down` down. */
  const swipe = (on: Element, x: number, by: number, down = 0) => {
    const touch = (type: string, clientX: number, clientY: number) => {
      const at = { identifier: 1, target: on, clientX, clientY };
      const e = new Event(type, { bubbles: true, cancelable: true });
      act(() => void on.dispatchEvent(Object.assign(e, { touches: type === "touchend" ? [] : [at] })));
    };
    touch("touchstart", x, 200);
    touch("touchmove", x + by / 2, 200 + down / 2);
    touch("touchmove", x + by, 200 + down);
    touch("touchend", x + by, 200 + down);
  };

  it("goes back with a swipe, from a to-do to its list and then to the lists", async () => {
    const { backend, user } = phone([todo("a", { title: "Call mom", start: "inbox" })]);
    await user.click(await screen.findByText("Call mom"));
    const detail = () => screen.queryByRole("complementary", { name: "To-do" });
    const notes = screen.getByRole("textbox", { name: "Notes" });
    await user.type(notes, "after six");
    // Across a field it's for the text, unless it starts at the screen's edge.
    swipe(notes, 100, 250);
    expect(document.querySelector(".swiped")).toBeNull();
    swipe(notes, 5, 300);
    await waitFor(() => expect(detail()).toBeNull());
    await waitFor(async () => expect((await backend.docs())[0].data.notes).toBe("after six"));

    const main = screen.getByRole("main");
    swipe(main, 100, 20, 300);
    swipe(main, 300, -250);
    expect(document.querySelector(".swiped")).toBeNull();
    swipe(main, 100, 250);
    await waitFor(() => expect(main).not.toBeVisible());
    expect(screen.getByRole("navigation", { name: "Lists" })).toBeVisible();
  });

  it("keeps what synced into the notes while they were being typed in", async () => {
    const { backend, user } = phone([todo("a", { title: "Shop", start: "inbox", notes: "milk\n" })]);
    await user.click(await screen.findByText("Shop"));
    const notes = screen.getByRole("textbox", { name: "Notes" });
    await user.type(notes, "eggs");
    await backend.update("a", { notes: "oats\nmilk\n" });
    // Another change here reloads the to-dos, and the field keeps what's typed.
    await user.type(screen.getByRole("textbox", { name: "Title" }), "ping");
    await user.click(screen.getByRole("button", { name: "Inbox" }));
    await waitFor(async () =>
      expect((await backend.docs())[0].data).toMatchObject({ title: "Shopping", notes: "oats\nmilk\neggs" }),
    );
  });

  it("stays in the list after adding a to-do, ready for the next", async () => {
    const { user } = phone([]);
    const entry = await screen.findByRole("textbox", { name: "New to-do" });
    await user.type(entry, "Buy milk{Enter}");
    expect(await screen.findByText("Buy milk")).toBeVisible();
    expect(screen.queryByRole("textbox", { name: "Title" })).toBeNull();
    expect(entry).toHaveValue("");
  });
});

describe("deviceName", () => {
  it("tells an iPhone and an iPad from a Mac", () => {
    const mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15";
    expect(deviceName({ userAgent: mac, maxTouchPoints: 0 })).toBe("Mac");
    expect(deviceName({ userAgent: mac, maxTouchPoints: 5 })).toBe("iPad");
    const iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15";
    expect(deviceName({ userAgent: iphone, maxTouchPoints: 5 })).toBe("iPhone");
  });
});

describe("syncLine", () => {
  it("says what the last round did", () => {
    expect(syncLine({ joined: true, busy: true }, NOW)).toBe("Syncing…");
    expect(syncLine({ joined: true, busy: false, error: "offline" }, NOW)).toBe("Sync failed: offline");
    const last = { at: NOW - 10_000, sent: 2, received: 3, changed: 3, skipped: 1, files: 0 };
    expect(syncLine({ joined: true, busy: false, last }, NOW)).toBe(
      "Synced just now: 2 sent, 3 received, 1 couldn't be read.",
    );
  });
});
