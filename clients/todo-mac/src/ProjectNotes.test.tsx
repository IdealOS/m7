import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { Doc } from "./sdk-types.ts";

const NOW = Date.UTC(2027, 0, 2, 12);
const doc = (type: string, id: string, data: Record<string, unknown>): Doc => ({
  id,
  type,
  created: NOW,
  updated: NOW,
  data,
});
const inGarden = { project: { $link: "g" } };
const seed = () => [
  doc("Project", "g", { title: "Garden", order: 1 }),
  doc("Project", "k", { title: "Kitchen", order: 2 }),
  doc("Todo", "t", { title: "Order seeds", start: "anytime", order: 1, ...inGarden }),
  doc("TextDocument", "beds", { title: "Raised beds", body: "Cedar boards", tags: ["spring"], ...inGarden }),
  doc("TextDocument", "old", { title: "Last year", body: "", tags: [], archived: true, ...inGarden }),
  doc("TextDocument", "bread", { title: "Bread", body: "Flour", tags: [] }),
  doc("TextDocument", "lost", { title: "Lost", body: "", tags: [], project: { $link: "elsewhere" } }),
];

async function setup(docs = seed()) {
  const backend = memoryBackend(docs, () => NOW);
  const user = userEvent.setup();
  render(<App backend={backend} now={() => NOW} />);
  const go = async (name: string) => user.click(await screen.findByRole("button", { name }));
  const data = async (id: string) => (await backend.notes()).find((d) => d.id === id)?.data;
  return { backend, user, go, data };
}
const projectNotes = () => screen.findByRole("region", { name: "Project notes" });
const pick = async (user: ReturnType<typeof userEvent.setup>, name: string) => {
  await user.click(within(screen.getByRole("region", { name: "Note" })).getByRole("button", { name: /Project$/ }));
  await user.click(await screen.findByRole("option", { name }));
};

describe("a project's notes", () => {
  it("are on its page with its to-dos, but not the archived ones", async () => {
    const { go } = await setup();
    await go("Garden");
    expect(screen.getByText("Order seeds")).toBeInTheDocument();
    const rows = within(await projectNotes()).getAllByRole("row");
    expect(rows.map((r) => r.getAttribute("aria-label"))).toEqual(["Raised beds"]);
    await go("Kitchen");
    expect(within(await projectNotes()).getByText("No notes yet.")).toBeInTheDocument();
  });

  it("open beside it, one thing at a time", async () => {
    const { user, go } = await setup();
    await go("Garden");
    await user.click(within(await projectNotes()).getByText("Raised beds"));
    expect(screen.getByRole("textbox", { name: "Title" })).toHaveValue("Raised beds");
    await user.click(screen.getByText("Order seeds"));
    expect(screen.queryByRole("region", { name: "Note" })).toBeNull();
    await user.click(within(await projectNotes()).getByText("Raised beds"));
    expect(screen.queryByRole("complementary", { name: "To-do" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Close note" }));
    expect(screen.queryByRole("region", { name: "Note" })).toBeNull();
  });

  it("can be made there", async () => {
    const { backend, user, go } = await setup();
    await go("Kitchen");
    await user.click(within(await projectNotes()).getByRole("button", { name: "New note" }));
    const title = await screen.findByRole("textbox", { name: "Title" });
    await waitFor(() => expect(title).toHaveFocus());
    await user.keyboard("Tiles");
    await waitFor(async () => {
      const made = (await backend.notes()).find((d) => d.data.title === "Tiles");
      expect(made?.data.project).toEqual({ $link: "k" });
    });
    expect(within(await projectNotes()).getByText("Tiles")).toBeInTheDocument();
  });

  it("leave it when archived", async () => {
    const { user, go, data } = await setup();
    await go("Garden");
    await user.click(within(await projectNotes()).getByText("Raised beds"));
    await user.click(screen.getByRole("button", { name: "Archive note" }));
    expect(await within(await projectNotes()).findByText("No notes yet.")).toBeInTheDocument();
    expect(await data("beds")).toMatchObject({ archived: true, ...inGarden });
  });
});

describe("a note's project", () => {
  it("is picked in Notes, and shown in its list", async () => {
    const { user, go, data } = await setup();
    await go("Notes");
    const list = await screen.findByRole("grid", { name: "Notes" });
    expect(within(list).getByText("Garden · #spring")).toBeInTheDocument();
    await user.click(within(list).getByText("Bread"));
    await pick(user, "Kitchen");
    await waitFor(async () => expect((await data("bread"))?.project).toEqual({ $link: "k" }));
    expect(await within(list).findByText("Kitchen")).toBeInTheDocument();
    await pick(user, "No project");
    await waitFor(async () => expect((await data("bread"))?.project ?? null).toBeNull());
  });

  it("that isn't here reads as none, and stays", async () => {
    const { backend, user, go, data } = await setup();
    const update = vi.spyOn(backend, "update");
    await go("Notes");
    await user.click(within(await screen.findByRole("grid", { name: "Notes" })).getByText("Lost"));
    await pick(user, "No project");
    expect(update).not.toHaveBeenCalled();
    expect((await data("lost"))?.project).toEqual({ $link: "elsewhere" });
  });
});
