import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { MemoryBackend } from "./backend.ts";
import type { Doc } from "./sdk-types.ts";

const NOW = Date.UTC(2026, 11, 11, 12);

const note = (id: string, title: string, body: string, updated = NOW - 60_000): Doc => ({
  id,
  type: "TextDocument",
  created: updated,
  updated,
  data: { title, body, format: "plain", tags: [] },
});

async function setup(seed: Doc[], backend: MemoryBackend = memoryBackend(seed, () => NOW)) {
  const user = userEvent.setup();
  render(<App backend={backend} now={() => NOW} />);
  await user.click(await screen.findByRole("button", { name: "Notes" }));
  const list = await screen.findByRole("grid", { name: "Notes" });
  const open = async (title: string) => {
    await user.click(within(list).getByText(title));
    return screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Text" });
  };
  const saved = async (id: string) => (await backend.notes()).find((d) => d.id === id)?.data;
  return { backend, user, list, open, saved };
}

/** A backend that holds each splice until `release` is called. */
function slow(backend: MemoryBackend) {
  const held: (() => void)[] = [];
  const splice = vi.fn(async (edit: Parameters<MemoryBackend["splice"]>[0]) => {
    await new Promise<void>((go) => held.push(go));
    return backend.splice(edit);
  });
  const release = async () => {
    await waitFor(() => expect(held.length).toBeGreaterThan(0));
    await act(async () => held.shift()?.());
  };
  return { backend: { ...backend, splice }, splice, release };
}

describe("the notes", () => {
  it("lists them, the most recently changed first, and searches titles and text", async () => {
    const { user, list } = await setup([
      note("a", "Bread", "340 g water", NOW - 5000),
      note("b", "Cabin", "Wi-Fi on the card", NOW - 1000),
      note("c", "", "no title here", NOW - 9000),
    ]);
    const names = () =>
      within(list)
        .queryAllByRole("row")
        .map((r) => r.getAttribute("aria-label") ?? r.textContent);
    expect(names().map((n) => n?.match(/Bread|Cabin|Untitled/)?.[0])).toEqual(["Cabin", "Bread", "Untitled"]);
    await user.type(screen.getByRole("searchbox", { name: "Search notes" }), "WATER bread");
    expect(within(list).getAllByRole("row")).toHaveLength(1);
    expect(within(list).getByText("Bread")).toBeInTheDocument();
    await user.type(screen.getByRole("searchbox", { name: "Search notes" }), " nope");
    expect(within(list).getByText("No notes found.")).toBeInTheDocument();
    // Notes aren't to-dos.
    await user.click(screen.getByRole("button", { name: /Anytime/ }));
    expect(screen.queryByText("Bread")).toBeNull();
  });

  it("makes a note, ready for its title, and deletes it", async () => {
    const { backend, user, list } = await setup([]);
    await user.click(screen.getByRole("button", { name: "New note" }));
    const title = await screen.findByRole("textbox", { name: "Title" });
    expect(title).toHaveFocus();
    await user.keyboard("Trip");
    await user.type(screen.getByRole("textbox", { name: "Text" }), "Pack\nsocks");
    await waitFor(async () =>
      expect((await backend.notes())[0]?.data).toEqual({
        title: "Trip",
        body: "Pack\nsocks",
        format: "plain",
        tags: [],
      }),
    );
    expect(within(list).getByText("Trip")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Delete note" }));
    await user.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete" }));
    await waitFor(async () => expect(await backend.notes()).toHaveLength(0));
    expect(await screen.findByText("No note selected")).toBeInTheDocument();
  });

  it("sends typing as small splices, their positions in characters", async () => {
    const backend = memoryBackend([note("a", "Trip", "🧦🌊 socks")], () => NOW);
    const splice = vi.spyOn(backend, "splice");
    const { user, open, saved } = await setup([], backend);
    const body = await open("Trip");
    // After the two emoji and the space: 5 UTF-16 units, 3 characters.
    await user.type(body, "red ", { initialSelectionStart: 5, initialSelectionEnd: 5 });
    await waitFor(async () => expect((await saved("a"))?.body).toBe("🧦🌊 red socks"));
    expect(splice.mock.calls[0][0]).toMatchObject({ field: "body", base: "🧦🌊 socks", at: 3, delete: 0, insert: "r" });
    expect(splice.mock.calls.map(([e]) => e.insert).join("")).toBe("red ");
    expect(body.selectionStart).toBe(9);
  });

  it("keeps the caret by its text when a change syncs in", async () => {
    const { backend, open } = await setup([note("a", "Trip", "Pack 🧦 socks\nBook a train")]);
    const body = await open("Trip");
    body.focus();
    // Around "🧦": 5 to 7 in UTF-16 units.
    body.setSelectionRange(5, 7);
    act(() => backend.receive("a", { title: "Trip north", body: "🌊 To do:\nPack 🧦 socks\nBook a ferry" }));
    await waitFor(() => expect(body).toHaveValue("🌊 To do:\nPack 🧦 socks\nBook a ferry"));
    expect(body.value.slice(body.selectionStart, body.selectionEnd)).toBe("🧦");
    expect(screen.getByRole("textbox", { name: "Title" })).toHaveValue("Trip north");
  });

  it("merges a change that syncs in with typing that hasn't been sent", async () => {
    const memory = memoryBackend([note("a", "Trip", "one two")], () => NOW);
    const { backend, splice, release } = slow(memory);
    const { user, open, saved } = await setup([], backend);
    const body = await open("Trip");
    await user.type(body, " three", { initialSelectionStart: 7, initialSelectionEnd: 7 });
    // The first letter is on its way when another device's change gets there first.
    act(() => memory.receive("a", { body: "zero one two!" }));
    await release();
    await waitFor(() => expect(body).toHaveValue("zero one two three!"));
    expect(body.selectionStart).toBe("zero one two three".length);
    await user.keyboard(" 🧦");
    while ((await saved("a"))?.body !== "zero one two three 🧦!") await release();
    expect(body).toHaveValue("zero one two three 🧦!");
    // The one that came too late did nothing, and was worked out again.
    expect(splice.mock.calls[0][0]).toMatchObject({ base: "one two", at: 7 });
    expect(splice.mock.calls[1][0]).toMatchObject({ base: "zero one two!", at: 12 });
  });

  it("leaves the field alone while an input method is composing", async () => {
    const { backend, open, saved } = await setup([note("a", "Trip", "one")]);
    const body = await open("Trip");
    body.focus();
    fireEvent.compositionStart(body);
    fireEvent.change(body, { target: { value: "onek" } });
    act(() => backend.receive("a", { body: "zero one" }));
    await act(async () => {});
    expect(body).toHaveValue("onek");
    expect((await saved("a"))?.body).toBe("zero one");
    fireEvent.change(body, { target: { value: "oneか" } });
    fireEvent.compositionEnd(body);
    await waitFor(() => expect(body).toHaveValue("zero oneか"));
    await waitFor(async () => expect((await saved("a"))?.body).toBe("zero oneか"));
  });

  it("closes a note that was deleted on another device", async () => {
    const { backend, open } = await setup([note("a", "Trip", "one")]);
    await open("Trip");
    act(() => backend.receive("a", null));
    expect(await screen.findByText("No note selected")).toBeInTheDocument();
  });

  it("says why a change couldn't be saved, and keeps what was typed", async () => {
    const backend = memoryBackend([note("a", "Trip", "one")], () => NOW);
    vi.spyOn(backend, "splice").mockRejectedValueOnce(new Error("the disk is full"));
    const { user, open, saved } = await setup([], backend);
    const body = await open("Trip");
    await user.type(body, "!");
    expect(await screen.findByRole("alert")).toHaveTextContent("the disk is full");
    expect(body).toHaveValue("one!");
    await user.type(body, "?");
    await waitFor(async () => expect((await saved("a"))?.body).toBe("one!?"));
  });

  it("isn't there where notes don't sync, as on an iPhone", async () => {
    const backend = { ...memoryBackend([]), types: async () => ["Todo", "Project", "Area"] };
    render(<App backend={backend} now={() => NOW} />);
    expect(await screen.findByRole("button", { name: /Inbox/ })).toBeInTheDocument();
    await act(async () => {});
    expect(screen.queryByRole("button", { name: "Notes" })).toBeNull();
  });
});
