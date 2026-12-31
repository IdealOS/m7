import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import { NotePreview } from "./NotePreview.tsx";
import { noteText } from "./noteText.ts";
import type { Doc } from "./sdk-types.ts";

function preview(md: string) {
  const follow = { onOpenLink: vi.fn(), onOpenDoc: vi.fn(), pictureUrl: (hash: string) => `picture:${hash}` };
  const text = noteText(md, () => {});
  render(<NotePreview text={text} {...follow} />);
  const page = screen.getByRole("article", { name: "Preview" });
  return { ...follow, text, page };
}

describe("a note's preview", () => {
  it("shows headings, emphasis and line breaks without their marks", () => {
    const { page } = preview(
      "# One *two*\n\nThree **four** ~~five~~ `six * seven`  \neight \\* &amp;\nnine\n\nTen\n---",
    );
    // The space beside a mark stays, where the page leaves it out.
    expect(page.innerHTML.replace(/(<h\d>)\s+|\s+(<\/h\d>)/g, "$1$2")).toBe(
      "<h1>One <em>two</em></h1>" +
        "<p>Three <strong>four</strong> <del>five</del> <code>six * seven</code><br>eight * &amp;\nnine</p>" +
        "<h2>Ten</h2>",
    );
  });

  it("nests lists, numbers them from where they start, and shows tasks", () => {
    const { page } = preview("- a\n  - b\n\n3. c\n4. d\n\n- [x] milk\n- [ ] eggs");
    expect(within(page).getByText("b").closest("ul")?.parentElement?.closest("li")).toHaveTextContent("a");
    expect(page.querySelector("ol")).toHaveAttribute("start", "3");
    const tasks = [...page.querySelectorAll("li.task")];
    expect(tasks.map((t) => [t.textContent.trim(), t.querySelector("[role=img]")?.getAttribute("aria-label")])).toEqual(
      [
        ["milk", "Done"],
        ["eggs", "To do"],
      ],
    );
  });

  it("shows tables, with cells that are empty or hold a bar", () => {
    const { page } = preview("| a | b | c |\n|---|:-:|--:|\n| 1 | | x \\| y |\n| 2 |");
    const cells = [...page.querySelectorAll("tr")].map((r) => [...r.children].map((c) => c.textContent));
    expect(cells).toEqual([
      ["a", "b", "c"],
      ["1", "", "x | y"],
      ["2", "", ""],
    ]);
    expect(page.querySelectorAll("th")[2]).toHaveStyle({ textAlign: "right" });
  });

  it("shows code as it's written, coloured, in a quote too", () => {
    const { page } = preview("```js\nconst a = 1;\n\n  b\n```\n\n> ```\n> x\n>\n>   y\n> ```");
    const [first, second] = page.querySelectorAll("pre");
    expect(first.textContent).toBe("const a = 1;\n\n  b");
    expect(within(first).getByText("const")).toHaveClass("code-keyword");
    expect(second.textContent).toBe("x\n\n  y");
  });

  it("never runs a note's HTML", () => {
    const { page } = preview('<img src=x onerror="alert(1)">\n\na <b onclick="x()">b</b> <!-- hidden -->');
    expect(page.querySelector("img, b")).toBeNull();
    expect(page).toHaveTextContent('<img src=x onerror="alert(1)">');
    expect(page).not.toHaveTextContent("hidden");
  });

  it("opens web links outside the window and notes inside it, and nothing else", async () => {
    const id = "0193a0a0-0000-7000-9000-000000000001";
    const { page, onOpenLink, onOpenDoc } = preview(
      `[site](https://a.example/x "T") [named][n] www.b.example ada@c.example <https://d.example> [note](doc:${id}#p=1)\n` +
        `[bad](javascript:alert(1)) [file](file:///etc/hosts) [not a link]\n\n[N]: https://e.example`,
    );
    const user = userEvent.setup();
    const links = within(page).getAllByRole("link");
    for (const link of links) await user.click(link);
    expect(onOpenLink.mock.calls.flat()).toEqual([
      "https://a.example/x",
      "https://e.example",
      "https://www.b.example",
      "mailto:ada@c.example",
      "https://d.example",
    ]);
    expect(onOpenDoc.mock.calls).toEqual([[id]]);
    // They have no address of their own that a click could take the window to.
    expect(page.querySelector("[href]")).toBeNull();
    expect(page).toHaveTextContent("bad file [not a link]");
  });

  it("shows pictures kept with the note, and only links to those on the web", () => {
    const hash = "ab".repeat(32);
    const { page } = preview(`![A cat](blob:${hash}) ![A dog](https://a.example/dog.png)`);
    expect(within(page).getByRole("img", { name: "A cat" })).toHaveAttribute("src", `picture:${hash}`);
    expect(within(page).queryByRole("img", { name: "A dog" })).toBeNull();
    expect(within(page).getByRole("link", { name: "A dog" })).toBeInTheDocument();
  });

  it("follows the note as it changes", () => {
    const { page, text } = preview("one");
    act(() => text.typed("# two"));
    expect(within(page).getByRole("heading", { name: "two" })).toBeInTheDocument();
  });
});

describe("the Preview button", () => {
  const note = (id: string, title: string, body: string, format: string): Doc => ({
    ...{ id, type: "TextDocument", created: 1, updated: 1 },
    data: { title, body, format, tags: [] },
  });

  it("swaps a Markdown note's text for its preview, from note to note, but not for plain text", async () => {
    const user = userEvent.setup();
    const id = "0193a0a0-0000-7000-9000-000000000002";
    const seed = [
      note("a", "Trip", `# Boots\n\nSee [the map](doc:${id})`, "markdown"),
      note(id, "Map", "*North*", "markdown"),
      note("c", "Key", "# as is", "plain"),
    ];
    render(<App backend={memoryBackend(seed)} />);
    await user.click(await screen.findByRole("button", { name: "Notes" }));
    await user.click(await screen.findByText("Trip"));
    const button = screen.getByRole("button", { name: "Preview" });
    expect(screen.getByRole("textbox", { name: "Text" })).toBeVisible();
    await user.click(button);
    expect(button).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("heading", { name: "Boots" })).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Text" })).toBeNull();
    await user.click(screen.getByRole("link", { name: "the map" }));
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Title" })).toHaveValue("Map"));
    expect(screen.getByRole("article", { name: "Preview" })).toHaveTextContent("North");
    await user.click(screen.getByText("Key"));
    expect(screen.queryByRole("button", { name: "Preview" })).toBeNull();
    expect(screen.getByRole("textbox", { name: "Text" })).toBeInTheDocument();
    // A new one is to write in.
    await user.click(screen.getByRole("button", { name: "New note" }));
    expect(await screen.findByRole("button", { name: "Preview" })).toHaveAttribute("aria-pressed", "false");
  });
});
