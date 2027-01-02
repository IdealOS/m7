import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";

const start = () => {
  render(<App backend={memoryBackend()} />);
  return userEvent.setup();
};
const scale = () => Number(document.documentElement.style.getPropertyValue("--text-scale"));

describe("the side panels", () => {
  it("collapse and come back, keep the focus, and stay as they were left", async () => {
    let user = start();
    const lists = screen.getByRole("navigation", { name: "Lists" });
    await user.click(screen.getByRole("button", { name: "Hide the sidebar" }));
    expect(lists).toHaveClass("collapsed");
    const show = screen.getByRole("button", { name: "Show the sidebar" });
    expect(show).toHaveFocus();
    expect(show).toHaveAttribute("aria-expanded", "false");
    cleanup();
    user = start();
    expect(screen.getByRole("navigation", { name: "Lists" })).toHaveClass("collapsed");
    await user.keyboard("{Tab}{Enter}");
    expect(screen.getByRole("navigation", { name: "Lists" })).not.toHaveClass("collapsed");
  });

  it("has the sidebar hide and show with Control-Command-S", async () => {
    const user = start();
    const lists = await screen.findByRole("navigation", { name: "Lists" });
    await user.keyboard("{Control>}{Meta>}s{/Meta}{/Control}");
    expect(lists).toHaveClass("collapsed");
    await user.keyboard("{Meta>}s{/Meta}");
    expect(lists).toHaveClass("collapsed");
    await user.keyboard("{Control>}{Meta>}s{/Meta}{/Control}");
    expect(lists).not.toHaveClass("collapsed");
  });

  it("collapse one by one", async () => {
    const user = start();
    await user.click(await screen.findByRole("button", { name: "Notes" }));
    await user.click(screen.getByRole("button", { name: "Hide the list of notes" }));
    expect(screen.getByRole("region", { name: "All notes" })).toHaveClass("collapsed");
    expect(screen.getByRole("navigation", { name: "Lists" })).not.toHaveClass("collapsed");
    await user.click(screen.getByRole("button", { name: "Query" }));
    await user.click(screen.getByRole("button", { name: "Hide the examples" }));
    expect(screen.getByRole("button", { name: "Show the examples" })).toBeInTheDocument();
  });
});

describe("the text's size", () => {
  it("goes up, down and back with Command, and is kept", async () => {
    let user = start();
    expect(scale()).toBe(1);
    await user.keyboard("{Meta>}={/Meta}{Meta>}+{/Meta}");
    expect(scale()).toBeCloseTo(15 / 13);
    await user.keyboard("{Meta>}-{/Meta}");
    expect(scale()).toBeCloseTo(14 / 13);
    cleanup();
    user = start();
    expect(scale()).toBeCloseTo(14 / 13);
    await user.keyboard("{Meta>}0{/Meta}");
    expect(scale()).toBe(1);
  });

  it("stops at the smallest and the biggest, and leaves plain typing alone", async () => {
    const user = start();
    await user.keyboard("{Meta>}--------------{/Meta}");
    expect(scale()).toBeCloseTo(11 / 13);
    await user.keyboard("{Meta>}=============={/Meta}");
    expect(scale()).toBeCloseTo(20 / 13);
    await user.type(screen.getByRole("textbox", { name: "New to-do" }), "2-1=0+");
    expect(scale()).toBeCloseTo(20 / 13);
    expect(screen.getByRole("textbox", { name: "New to-do" })).toHaveValue("2-1=0+");
  });
});
