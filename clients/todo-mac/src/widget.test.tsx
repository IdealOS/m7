import { act, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { projectOf, todoOf } from "../../../apps/todo/src/todo.ts";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { Doc } from "./sdk-types.ts";
import { WIDGET_DAYS, WIDGET_TODOS, widgetTasks } from "./widget.ts";
import type { WidgetTasks } from "./widget.ts";

// 2026-12-11, midday UTC.
const NOW = Date.UTC(2026, 11, 11, 12);
const TODAY = "2026-12-11";

const todo = (id: string, data: Record<string, unknown>): Doc => ({
  id,
  type: "Todo",
  created: NOW,
  updated: NOW,
  data: { notes: "", checklist: [], tags: [], start: "anytime", order: 1, ...data },
});
const cabin: Doc = { id: "p", type: "Project", created: NOW, updated: NOW, data: { title: "Cabin", order: 1 } };

describe("what the widgets are given", () => {
  const given = (...docs: Doc[]) => widgetTasks(docs.map(todoOf), [projectOf(cabin)], TODAY);

  it("has each day's open to-dos, so the next day comes without the app", () => {
    const { days, todos } = given(
      todo("now", { title: "Water plants", when: TODAY }),
      todo("next", { title: "Pack", when: "2026-12-12", project: { $link: "p" } }),
      todo("due", { title: "Pay", deadline: "2026-12-13" }),
      todo("done", { title: "Shop", when: TODAY, completed: NOW }),
    );
    expect(days).toHaveLength(WIDGET_DAYS);
    expect(days.slice(0, 3).map((d) => [d.day, d.today.first])).toEqual([
      [TODAY, ["now"]],
      ["2026-12-12", ["now", "next"]],
      ["2026-12-13", ["now", "next", "due"]],
    ]);
    expect(todos.next).toEqual({ title: "Pack", project: "Cabin" });
    expect(todos.due).toEqual({ title: "Pay", deadline: "2026-12-13" });
    expect(todos).not.toHaveProperty("done");
  });

  it("counts a whole list, and has only its first to-dos, without their notes", () => {
    const many = Array.from({ length: 30 }, (_, n) =>
      todo(`t${n}`, { title: `${n} ${"long ".repeat(100)}`, notes: "secret", start: "inbox", order: n }),
    );
    const { days, todos } = given(...many);
    expect(days[0].inbox.count).toBe(30);
    expect(days[0].inbox.first).toEqual(many.slice(0, WIDGET_TODOS).map((d) => d.id));
    expect(Object.keys(todos)).toHaveLength(WIDGET_TODOS);
    expect(JSON.stringify({ days, todos })).not.toContain("secret");
    expect(todos.t0.title.length).toBeLessThan(130);
  });
});

describe("the widgets and the window", () => {
  const setup = (...docs: Doc[]) => {
    const backend = memoryBackend(docs, () => NOW);
    const shown = () => JSON.parse(backend.inWidgets() ?? "null") as WidgetTasks | null;
    return { backend, shown, open: () => render(<App backend={backend} now={() => NOW} />) };
  };

  it("show a change that syncs in", async () => {
    const { backend, shown, open } = setup(todo("a", { title: "Water plants", when: TODAY }));
    open();
    await waitFor(() => expect(shown()?.days[0].today.count).toBe(1));
    act(() => backend.receive("a", { completed: NOW }));
    await waitFor(() =>
      expect(shown()).toMatchObject({ days: [{ today: { count: 0 } }, ...Array(6).fill({})], todos: {} }),
    );
  });

  it("open the to-do tapped in one, in its list", async () => {
    const { backend, open } = setup(todo("a", { title: "Water plants", when: TODAY }), todo("b", { title: "Read" }));
    open();
    await screen.findByRole("button", { name: /Today/ });
    act(() => backend.tapWidget({ list: "today", todo: "a" }));
    expect(await screen.findByRole("textbox", { name: "Title" })).toHaveValue("Water plants");
    expect(within(screen.getByRole("grid", { name: "Today" })).getByText("Water plants")).toBeInTheDocument();
  });

  it("open what was tapped to start the app, and a list for a to-do that's gone", async () => {
    const { backend, open } = setup(todo("a", { title: "Read" }));
    backend.tapWidget({ list: "anytime", todo: "gone" });
    open();
    expect(await screen.findByRole("grid", { name: "Anytime" })).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Title" })).toBeNull();
  });
});
