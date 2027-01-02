import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { redo, undo } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { MemoryBackend } from "./backend.ts";
import type { Doc } from "./sdk-types.ts";

const NOW = Date.UTC(2026, 11, 11, 12);

const note = (id: string, title: string, body: string, updated = NOW - 60_000, more = {}): Doc => ({
  id,
  type: "TextDocument",
  created: updated,
  updated,
  data: { title, body, format: "plain", tags: [], ...more },
});

/** The open note's text, as someone at the keyboard has it. */
function textOf(field: HTMLElement) {
  const view = EditorView.findFromDOM(field);
  if (!view) throw new Error("no editor there");
  return {
    field,
    view,
    value: () => view.state.doc.toString(),
    selected: () => view.state.sliceDoc(view.state.selection.main.from, view.state.selection.main.to),
    caret: () => view.state.selection.main.head,
    /** Put the caret at `from`, or select from there to `to`. */
    select: (from: number, to = from) =>
      act(() => {
        view.focus();
        view.dispatch({ selection: { anchor: from, head: to } });
      }),
    type: async (text: string) => {
      for (const c of text)
        await act(async () => view.dispatch({ ...view.state.replaceSelection(c), userEvent: "input.type" }));
    },
    undo: () => act(async () => void undo(view)),
    redo: () => act(async () => void redo(view)),
  };
}

async function setup(seed: Doc[], backend: MemoryBackend = memoryBackend(seed, () => NOW)) {
  const user = userEvent.setup();
  render(<App backend={backend} now={() => NOW} />);
  await user.click(await screen.findByRole("button", { name: "Notes" }));
  const list = await screen.findByRole("grid", { name: "Notes" });
  const open = async (title: string) => {
    await user.click(within(list).getByText(title));
    return textOf(screen.getByRole("textbox", { name: "Text" }));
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
    await textOf(screen.getByRole("textbox", { name: "Text" })).type("Pack\nsocks");
    await waitFor(async () =>
      expect((await backend.notes())[0]?.data).toEqual({
        title: "Trip",
        body: "Pack\nsocks",
        format: "markdown",
        tags: [],
      }),
    );
    expect(within(list).getByText("Trip")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Delete note" }));
    await user.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete" }));
    await waitFor(async () => expect(await backend.notes()).toHaveLength(0));
    expect(await screen.findByText("No note selected")).toBeInTheDocument();
  });

  it("archives a note, which only the archive then lists and finds", async () => {
    const { user, list, open, saved } = await setup([note("a", "Bread", "water"), note("b", "Cabin", "water too")]);
    await open("Bread");
    await user.click(screen.getByRole("button", { name: "Archive note" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Archived “Bread”.");
    expect((await saved("a"))?.archived).toBe(true);
    expect(within(list).queryByText("Bread")).toBeNull();
    await user.type(screen.getByRole("searchbox", { name: "Search notes" }), "water");
    expect(within(list).getAllByRole("row")).toHaveLength(1);

    await user.click(screen.getByRole("radio", { name: "Archived" }));
    const archive = screen.getByRole("grid", { name: "Archived notes" });
    expect(within(archive).getAllByRole("row")).toHaveLength(1);
    await user.type(screen.getByRole("searchbox", { name: "Search the archive" }), "water");
    await user.click(within(archive).getByText("Bread"));
    await user.click(screen.getByRole("button", { name: "Unarchive note" }));
    expect(await within(archive).findByText("No notes found.")).toBeInTheDocument();
    expect(await saved("a")).not.toHaveProperty("archived");
  });

  it("brings a deleted note back, at once or later", async () => {
    const { backend, user, open } = await setup([note("a", "Bread", "340 g water")]);
    const remove = async () => {
      await open("Bread");
      await user.click(screen.getByRole("button", { name: "Delete note" }));
      await user.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete" }));
      await waitFor(async () => expect(await backend.notes()).toHaveLength(0));
    };
    await remove();
    await user.click(await screen.findByRole("button", { name: "Undo" }));
    await waitFor(async () => expect(await backend.notes()).toHaveLength(1));
    await remove();
    await user.click(screen.getByRole("radio", { name: "Deleted" }));
    await user.click(await screen.findByRole("button", { name: "Put back Bread" }));
    expect(await screen.findByText("Nothing has been deleted.")).toBeInTheDocument();
    expect((await backend.notes())[0]?.data.body).toBe("340 g water");
  });

  it("sends typing as small splices, their positions in characters", async () => {
    const backend = memoryBackend([note("a", "Trip", "🧦🌊 socks")], () => NOW);
    const splice = vi.spyOn(backend, "splice");
    const { open, saved } = await setup([], backend);
    const body = await open("Trip");
    // After the two emoji and the space: 5 UTF-16 units, 3 characters.
    body.select(5);
    await body.type("red ");
    await waitFor(async () => expect((await saved("a"))?.body).toBe("🧦🌊 red socks"));
    expect(splice.mock.calls[0][0]).toMatchObject({ field: "body", base: "🧦🌊 socks", at: 3, delete: 0, insert: "r" });
    expect(splice.mock.calls.map(([e]) => e.insert).join("")).toBe("red ");
    expect(body.caret()).toBe(9);
  });

  it("keeps the caret by its text when a change syncs in", async () => {
    const { backend, open } = await setup([note("a", "Trip", "Pack 🧦 socks\nBook a train")]);
    const body = await open("Trip");
    // Around "🧦": 5 to 7 in UTF-16 units.
    body.select(5, 7);
    act(() => backend.receive("a", { title: "Trip north", body: "🌊 To do:\nPack 🧦 socks\nBook a ferry" }));
    await waitFor(() => expect(body.value()).toBe("🌊 To do:\nPack 🧦 socks\nBook a ferry"));
    expect(body.selected()).toBe("🧦");
    expect(screen.getByRole("textbox", { name: "Title" })).toHaveValue("Trip north");
  });

  it("merges a change that syncs in with typing that hasn't been sent", async () => {
    const memory = memoryBackend([note("a", "Trip", "one two")], () => NOW);
    const { backend, splice, release } = slow(memory);
    const { open, saved } = await setup([], backend);
    const body = await open("Trip");
    body.select(7);
    await body.type(" three");
    // The first letter is on its way when another device's change gets there first.
    act(() => memory.receive("a", { body: "zero one two!" }));
    await release();
    await waitFor(() => expect(body.value()).toBe("zero one two three!"));
    expect(body.caret()).toBe("zero one two three".length);
    await body.type(" 🧦");
    while ((await saved("a"))?.body !== "zero one two three 🧦!") await release();
    expect(body.value()).toBe("zero one two three 🧦!");
    // The one that came too late did nothing, and was worked out again.
    expect(splice.mock.calls[0][0]).toMatchObject({ base: "one two", at: 7 });
    expect(splice.mock.calls[1][0]).toMatchObject({ base: "zero one two!", at: 12 });
  });

  it("leaves the field alone while an input method is composing", async () => {
    const { backend, open, saved } = await setup([note("a", "Trip", "one")]);
    const body = await open("Trip");
    body.select(3);
    fireEvent.compositionStart(body.field);
    await body.type("k");
    act(() => backend.receive("a", { body: "zero one" }));
    await act(async () => {});
    expect(body.value()).toBe("onek");
    expect((await saved("a"))?.body).toBe("zero one");
    body.select(3, 4);
    await body.type("か");
    fireEvent.compositionEnd(body.field);
    await waitFor(() => expect(body.value()).toBe("zero oneか"));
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
    const { open, saved } = await setup([], backend);
    const body = await open("Trip");
    body.select(3);
    await body.type("!");
    expect(await screen.findByRole("alert")).toHaveTextContent("the disk is full");
    expect(body.value()).toBe("one!");
    await body.type("?");
    await waitFor(async () => expect((await saved("a"))?.body).toBe("one!?"));
  });

  it("isn't there where notes don't sync, as on an iPhone", async () => {
    const backend = { ...memoryBackend([]), types: async () => ["Todo", "Project", "Area"] };
    render(<App backend={backend} now={() => NOW} />);
    expect(await screen.findByRole("button", { name: /Inbox/ })).toBeInTheDocument();
    await act(async () => {});
    expect(screen.queryByRole("button", { name: "Notes" })).toBeNull();
  });

  it("undoes what was typed here, never what synced in", async () => {
    const { backend, open, saved } = await setup([note("a", "Trip", "one two", undefined, { format: "markdown" })]);
    const body = await open("Trip");
    body.select(7);
    await body.type(" three");
    act(() => backend.receive("a", { body: "zero one two three" }));
    await waitFor(() => expect(body.value()).toBe("zero one two three"));
    await body.undo();
    expect(body.value()).toBe("zero one two");
    await body.undo();
    expect(body.value()).toBe("zero one two");
    await waitFor(async () => expect((await saved("a"))?.body).toBe("zero one two"));
    await body.redo();
    await waitFor(async () => expect((await saved("a"))?.body).toBe("zero one two three"));
  });

  it("keeps the line breaks another device made", async () => {
    const { open, saved } = await setup([note("a", "Trip", "one\r\ntwo\r\n")]);
    const body = await open("Trip");
    expect(body.value()).toBe("one\ntwo\n");
    body.select(7);
    await body.type("!");
    body.select(0);
    await body.type("zero\n");
    await waitFor(async () => expect((await saved("a"))?.body).toBe("zero\none\r\ntwo!\r\n"));
  });

  it("indents with Tab, and goes on to the next control with it after Escape", async () => {
    const { user, open, saved } = await setup([note("a", "Trip", "one\n- two\n- three")]);
    const is = (text: string) => waitFor(async () => expect((await saved("a"))?.body).toBe(text));
    const body = await open("Trip");
    body.select(3);
    await user.tab();
    await is("one    \n- two\n- three");
    // A list's item goes a level in, wherever the caret is in it.
    body.select("one    \n- tw".length);
    await user.tab();
    await is("one    \n    - two\n- three");
    await user.tab({ shift: true });
    await is("one    \n- two\n- three");
    expect(body.field).toHaveFocus();
    // The editor goes by key codes here, which user-event leaves out. A key it doesn't
    // take is the browser's, and moves the focus.
    fireEvent.keyDown(body.field, { key: "Escape", keyCode: 27 });
    expect(fireEvent.keyDown(body.field, { key: "Tab", keyCode: 9 })).toBe(true);
    await is("one    \n- two\n- three");
  });
});

describe("Return in a list", () => {
  /** What Return makes of `text`, where | is the caret. */
  const pressed = async (text: string, format = "markdown") => {
    const at = text.indexOf("|");
    const { open } = await setup([note("a", "Trip", text.replace("|", ""), undefined, { format })]);
    const body = await open("Trip");
    body.select(at);
    fireEvent.keyDown(body.field, { key: "Enter", keyCode: 13 });
    await body.type("!");
    return body.value();
  };

  it.each([
    ["a bullet", "- milk|", "- milk\n- !"],
    ["another bullet", "* milk|", "* milk\n* !"],
    ["the next number", "1. milk|", "1. milk\n2. !"],
    ["a number in the middle", "1. milk|\n2. eggs", "1. milk\n2. !\n3. eggs"],
    ["a box, unchecked", "- [x] milk|", "- [x] milk\n- [ ] !"],
    ["a level in", "- milk\n    - oat|", "- milk\n    - oat\n    - !"],
    ["the rest of a split item", "- milk |and eggs", "- milk\n- !and eggs"],
    ["the end of the list, from an empty item", "- milk\n- |", "- milk\n!"],
    ["the end of the list, from an empty box", "- [ ] milk\n- [ ] |", "- [ ] milk\n!"],
    ["a level out, from an empty item", "- milk\n    - oat\n    - |", "- milk\n    - oat\n- !"],
    ["only a line, outside a list", "milk|", "milk\n!"],
    ["only a line, in code", "```\n- milk|\n```", "```\n- milk\n!\n```"],
  ])("makes %s", async (_, text, after) => {
    expect(await pressed(text)).toBe(after);
  });

  it("only ends the line in plain text", async () => {
    expect(await pressed("- milk|", "plain")).toBe("- milk\n!");
  });
});

describe("a note's format", () => {
  const styled = (field: HTMLElement, text: string) =>
    [...field.querySelectorAll("span")].some((s) => s.textContent === text && s.className !== "");

  it("styles Markdown and leaves plain text as it is, and can be changed", async () => {
    const body = "# Trip\n\n**bold** and *slanted*\n\n> said\n\n```rust\nfn main() {}\n```";
    const { user, open, saved } = await setup([
      note("a", "Marked", body, undefined, { format: "markdown" }),
      note("b", "Plain", body),
    ]);
    const plain = await open("Plain");
    expect(plain.field.querySelector(".cm-line span")).toBeNull();
    expect(plain.field).not.toHaveClass("code");
    const marked = await open("Marked");
    // Monospaced, and each part with a look of its own.
    expect(marked.field).toHaveClass("code");
    const looks = ["Trip", "bold", "slanted", "said", "fn"].map(
      (t) => [...marked.field.querySelectorAll("span")].find((e) => e.textContent?.trim() === t)?.className,
    );
    expect(looks.every(Boolean)).toBe(true);
    expect(new Set(looks).size).toBe(looks.length);

    await user.click(screen.getByRole("button", { name: /Format/ }));
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["Plain text", "Markdown"]);
    await user.click(screen.getByRole("option", { name: "Plain text" }));
    await waitFor(async () => expect((await saved("a"))?.format).toBe("plain"));
    // The same editor, its text and undo as they were.
    expect(marked.field).toBeInTheDocument();
    expect(marked.field.querySelector(".cm-line span")).toBeNull();
    expect(marked.field).not.toHaveClass("code");
    expect((await saved("a"))?.body).toBe(body);
  });

  it("shows a Markdown note's tasks as checkboxes, which a click or a key checks", async () => {
    const body = "- [ ] milk\n1. [x] eggs\n\n```\n- [ ] code\n```\n\nbread";
    const { user, open, saved } = await setup([note("a", "Shopping", body, undefined, { format: "markdown" })]);
    const text = await open("Shopping");
    const boxes = () => within(text.field).getAllByRole("checkbox");
    expect(boxes().map((b) => b.getAttribute("aria-checked"))).toEqual(["false", "true"]);
    // The code block's isn't one, and a number stays.
    expect(text.field.textContent).toContain("1. ");
    expect(text.field.textContent).toContain("- [ ] code");
    await user.click(boxes()[0]);
    expect(text.value()).toBe(body.replace("[ ] milk", "[x] milk"));
    await waitFor(async () => expect((await saved("a"))?.body).toBe(text.value()));
    // Both are checked, so the shortcut unchecks both.
    const mac = navigator.platform.startsWith("Mac");
    const press = () =>
      fireEvent.keyDown(text.field, { key: "U", keyCode: 85, shiftKey: true, metaKey: mac, ctrlKey: !mac });
    text.select(8, 20);
    press();
    expect(text.value()).toBe(body.replace("[x] eggs", "[ ] eggs"));
    // A line that isn't a task becomes one.
    text.select(text.value().length);
    press();
    expect(text.value()).toMatch(/\n- \[ \] bread$/);
    expect(text.caret()).toBe(text.value().length);
    await text.undo();
    expect(text.value()).toMatch(/\nbread$/);
  });

  it("completes emoji by name, in words but not in code", async () => {
    const { open, saved } = await setup([
      note("a", "Plans", "", undefined, { format: "markdown" }),
      note("b", "main.rs", "", undefined, { format: "rust" }),
    ]);
    const text = await open("Plans");
    act(() => text.view.focus());
    await text.type("at 10:30 :tad");
    const list = await screen.findByRole("listbox");
    expect(within(list).getAllByRole("option")[0]).toHaveTextContent("🎉 tada");
    fireEvent.keyDown(text.field, { key: "Tab", keyCode: 9 });
    expect(text.value()).toBe("at 10:30 🎉");
    expect(text.view.hasFocus).toBe(true);
    await waitFor(async () => expect((await saved("a"))?.body).toBe("at 10:30 🎉"));

    const code = await open("main.rs");
    act(() => code.view.focus());
    await code.type(" :tad");
    await act(() => new Promise((done) => setTimeout(done, 200)));
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("keeps another format when the text is edited", async () => {
    const { user, open, saved } = await setup([note("a", "main.rs", "fn main() {}", undefined, { format: "rust" })]);
    const body = await open("main.rs");
    expect(styled(body.field, "fn")).toBe(true);
    body.select(12);
    await body.type("\n");
    await waitFor(async () => expect(await saved("a")).toMatchObject({ body: "fn main() {}\n", format: "rust" }));
    await user.click(screen.getByRole("button", { name: /Format/ }));
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["Plain text", "Markdown", "Rust"]);
  });
});

describe("a note's tags", () => {
  const tagged = (id: string, title: string, tags: string[], ago = 0) => note(id, title, "", NOW - ago, { tags });
  const field = () => screen.getByRole("combobox", { name: "Add a tag" });

  it("adds them with Return, a comma or on leaving the field, and takes them off", async () => {
    const { user, open, saved } = await setup([tagged("a", "Trip", [])]);
    const tags = async () => (await saved("a"))?.tags;
    await open("Trip");
    await user.type(field(), "travel{Enter}");
    await waitFor(async () => expect(await tags()).toEqual(["travel"]));
    expect(field()).toHaveValue("");
    await user.type(field(), "by the sea, travel, food");
    await waitFor(async () => expect(await tags()).toEqual(["travel", "by the sea"]));
    expect(field()).toHaveValue("food");
    await user.click(screen.getByRole("textbox", { name: "Title" }));
    await waitFor(async () => expect(await tags()).toEqual(["travel", "by the sea", "food"]));
    expect(field()).toHaveValue("");

    await user.click(await screen.findByRole("button", { name: "Remove by the sea" }));
    await waitFor(async () => expect(await tags()).toEqual(["travel", "food"]));
    // By keyboard too.
    act(() =>
      within(screen.getByRole("grid", { name: "Tags" }))
        .getAllByRole("row")[0]
        .focus(),
    );
    await user.keyboard("{Delete}");
    await waitFor(async () => expect(await tags()).toEqual(["food"]));
  });

  it("suggests the tags other notes have", async () => {
    const { user, open, saved } = await setup([
      tagged("a", "Trip", ["travel"]),
      tagged("b", "Beds", ["garden", "travel"]),
      tagged("c", "Bread", ["recipes"]),
    ]);
    await open("Trip");
    await user.type(field(), "r");
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["recipes", "garden"]);
    await user.keyboard("{ArrowDown}{Enter}");
    await waitFor(async () => expect((await saved("a"))?.tags).toEqual(["travel", "recipes"]));
    expect(field()).toHaveValue("");
    await user.type(field(), "gar");
    await user.click(screen.getByRole("option", { name: "garden" }));
    await waitFor(async () => expect((await saved("a"))?.tags).toEqual(["travel", "recipes", "garden"]));
    expect(field()).toHaveValue("");
  });

  it("leaves a tag that has just synced in, and shows one there twice once", async () => {
    const memory = memoryBackend([tagged("a", "Trip", ["travel", "both", "both"])], () => NOW);
    const { user, open, saved } = await setup([], memory);
    await open("Trip");
    expect(screen.getAllByRole("button", { name: /^Remove/ })).toHaveLength(2);
    // In the database, but the window hasn't been told yet.
    const update = memory.update;
    await memory.update("a", { tags: ["travel", "both", "both", "theirs"] });
    vi.spyOn(memory, "update").mockImplementation(update);
    await user.type(field(), "mine{Enter}");
    await waitFor(async () => expect((await saved("a"))?.tags).toEqual(["travel", "both", "theirs", "mine"]));
    expect(await screen.findByRole("button", { name: "Remove theirs" })).toBeInTheDocument();
  });

  it("keeps what was typed when it couldn't be saved", async () => {
    const backend = memoryBackend([tagged("a", "Trip", [])], () => NOW);
    vi.spyOn(backend, "update").mockRejectedValueOnce(new Error("the disk is full"));
    const { user, open } = await setup([], backend);
    await open("Trip");
    await user.type(field(), "travel{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("the disk is full");
    expect(field()).toHaveValue("travel");
  });

  it("shows them in the list, which can show only one tag's notes, and search finds them", async () => {
    const { user, list } = await setup([
      tagged("a", "Trip", ["travel", "lists"], 1),
      tagged("b", "Beds", ["garden"], 2),
      tagged("c", "Cabin", ["travel"], 3),
    ]);
    const names = () =>
      within(list)
        .getAllByRole("row")
        .map((r) => r.textContent?.match(/Trip|Beds|Cabin/)?.[0]);
    expect(within(list).getByText("#travel #lists")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Show tag/ }));
    await user.click(screen.getByRole("option", { name: "travel" }));
    expect(names()).toEqual(["Trip", "Cabin"]);
    await user.click(screen.getByRole("button", { name: /Show tag/ }));
    await user.click(screen.getByRole("option", { name: "Any tag" }));
    expect(names()).toHaveLength(3);
    await user.type(screen.getByRole("searchbox", { name: "Search notes" }), "#GARD");
    expect(names()).toEqual(["Beds"]);
  });

  it("changes nothing else of a note, and no file on a server", async () => {
    const backend = memoryBackend([tagged("a", "Trip", []), note("b", "hosts", "", NOW, { remote: { server: "s" } })]);
    await expect(backend.update("a", { body: "x" })).rejects.toThrow("doesn't set a note's body");
    await expect(backend.update("b", { tags: ["x"] })).rejects.toThrow("on a server");
    expect((await backend.notes()).map((d) => d.id)).toEqual(["a"]);
  });
});

describe("the notes on a phone", () => {
  const phone = async (seed: Doc[]) => {
    const wide = window.matchMedia;
    vi.spyOn(window, "matchMedia").mockImplementation((q) => Object.assign(wide(q), { matches: true }));
    const user = userEvent.setup();
    const backend = memoryBackend(seed, () => NOW);
    render(<App backend={backend} now={() => NOW} />);
    await user.click(await screen.findByRole("button", { name: "Lists" }));
    await user.click(screen.getByRole("button", { name: "Notes" }));
    return { backend, user, list: await screen.findByRole("grid", { name: "Notes" }) };
  };
  afterEach(() => vi.restoreAllMocks());

  it("shows the lists, the notes or a note, one at a time", async () => {
    const { user, list } = await phone([note("a", "Bread", "340 g water"), note("b", "Cabin", "a card")]);
    expect(screen.queryByRole("navigation", { name: "Lists" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Note" })).toBeNull();
    await user.click(within(list).getByText("Bread"));
    expect(screen.getByRole("region", { name: "Note" })).toBeVisible();
    expect(list.closest("[inert]")).not.toBeNull();
    await user.click(screen.getByRole("button", { name: "Notes" }));
    expect(screen.queryByRole("region", { name: "Note" })).toBeNull();
    expect(list.closest("[inert]")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Lists" }));
    expect(screen.getByRole("navigation", { name: "Lists" })).toBeVisible();
    expect(screen.queryByRole("grid", { name: "Notes" })).toBeNull();
  });

  it("saves what was typed on the way back, and opens the same note again", async () => {
    const { backend, user, list } = await phone([note("a", "Bread", "water")]);
    await user.click(within(list).getByText("Bread"));
    await textOf(screen.getByRole("textbox", { name: "Text" })).type("340 g ");
    await user.click(screen.getByRole("button", { name: "Notes" }));
    await waitFor(async () => expect((await backend.notes())[0].data.body).toBe("340 g water"));
    await user.click(within(list).getByText("Bread"));
    expect(textOf(screen.getByRole("textbox", { name: "Text" })).value()).toBe("340 g water");
  });

  it("starts from the list when it's opened from the lists", async () => {
    const { user, list } = await phone([note("a", "Bread", "water")]);
    await user.click(within(list).getByText("Bread"));
    await user.click(screen.getByRole("button", { name: "Notes" }));
    await user.click(screen.getByRole("button", { name: "Lists" }));
    await user.click(screen.getByRole("button", { name: "Notes" }));
    expect(await screen.findByRole("grid", { name: "Notes" })).toBeVisible();
    expect(screen.queryByRole("region", { name: "Note" })).toBeNull();
  });
});
