import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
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

describe("syncLine", () => {
  it("says what the last round did", () => {
    expect(syncLine({ joined: true, busy: true }, NOW)).toBe("Syncing…");
    expect(syncLine({ joined: true, busy: false, error: "offline" }, NOW)).toBe("Sync failed: offline");
    const last = { at: NOW - 10_000, sent: 2, received: 3, changed: 3, skipped: 1 };
    expect(syncLine({ joined: true, busy: false, last }, NOW)).toBe(
      "Synced just now: 2 sent, 3 received, 1 couldn't be read.",
    );
  });
});
