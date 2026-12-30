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
