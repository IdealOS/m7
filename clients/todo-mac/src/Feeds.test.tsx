import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { MemoryBackend } from "./backend.ts";
import { sampleFeeds } from "./sample.ts";
import type { Doc } from "./sdk-types.ts";

const NOW = Date.UTC(2026, 11, 11, 12);

async function setup(seed: Doc[] = sampleFeeds(NOW), backend: MemoryBackend = memoryBackend(seed, () => NOW)) {
  const user = userEvent.setup();
  render(<App backend={backend} now={() => NOW} />);
  await user.click(await screen.findByRole("button", { name: /^Feeds/ }));
  const list = () => screen.getByRole("grid", { name: "Items" });
  const names = () =>
    within(list())
      .queryAllByRole("row")
      .map((r) => r.querySelector(".note-name")?.textContent);
  const pick = async (name: string) => {
    await user.click(screen.getByRole("button", { name: /Show$/ }));
    // A feed's name comes with how many are unread.
    await user.click(await screen.findByRole("option", { name: new RegExp(`^${name}`) }));
  };
  const item = async (title: string) => (await backend.feeds()).items.find((d) => d.data.title === title);
  await waitFor(() => expect(screen.queryByText("Nothing open") ?? screen.getByText(/No feeds yet/)).toBeVisible());
  return { backend, user, list, names, pick, item };
}

const NIGHT = "The night line is back, with one more stop";
const GARLIC = "Garlic goes in now, not in spring";
const FOG = "Fog all the way across";

describe("the feeds", () => {
  it("lists what's unread, and shows an item, which is then read", async () => {
    const { user, list, names, item } = await setup();
    expect(names()).toEqual([NIGHT, GARLIC, FOG]);
    expect(screen.getByRole("button", { name: /^Feeds/ })).toHaveTextContent("3");
    await user.click(within(list()).getByText(NIGHT));
    const article = await screen.findByRole("article", { name: NIGHT });
    expect(await within(article).findByRole("heading", { name: "What's new" })).toBeVisible();
    expect(within(article).getAllByRole("listitem")).toHaveLength(3);
    expect(within(article).getByRole("columnheader", { name: "Leaves" })).toBeVisible();
    // It stays in the list, so the next one is where it was.
    expect(names()).toEqual([NIGHT, GARLIC, FOG]);
    expect(screen.getByRole("button", { name: /^Feeds/ })).toHaveTextContent("2");
    await waitFor(async () => expect((await item(NIGHT))?.data.read).toBe(true));
    await user.click(screen.getByRole("button", { name: "Mark as unread" }));
    await waitFor(async () => expect((await item(NIGHT))?.data.read).toBe(false));
  });

  it("opens links and pictures in the browser, and loads none itself", async () => {
    const backend = memoryBackend(sampleFeeds(NOW), () => NOW);
    const openLink = vi.fn(async () => {});
    const { user, list } = await setup([], { ...backend, openLink });
    await user.click(within(list()).getByText(NIGHT));
    await user.click(await screen.findByRole("link", { name: "a new map" }));
    expect(openLink).toHaveBeenLastCalledWith("https://tram.example/map");
    await user.click(screen.getByRole("link", { name: "A tram on the bridge at dusk" }));
    expect(openLink).toHaveBeenLastCalledWith("https://tram.example/bridge.jpg");
    await user.click(screen.getByRole("button", { name: "Open in browser" }));
    expect(openLink).toHaveBeenLastCalledWith("https://tram.example/item");
    expect(document.querySelector("article img, article a[href]")).toBeNull();
  });

  it("narrows the list to a feed, the starred items or a search", async () => {
    const { user, list, names, pick, item } = await setup();
    await pick("Tram Notes");
    expect(names()).toHaveLength(3);
    await pick("Night Ferry Log");
    expect(screen.getByText("The server had a problem (503).")).toBeVisible();
    await pick("Starred");
    expect(names()).toEqual(["Why the 6 squeals on the corner of Hill Street"]);
    await pick("All items");
    await user.type(screen.getByRole("searchbox", { name: "Search items" }), "PORPOISE");
    expect(names()).toEqual([FOG]);
    await user.click(within(list()).getByText(FOG));
    await user.click(await screen.findByRole("button", { name: "Star" }));
    await waitFor(async () => expect((await item(FOG))?.data.starred).toBe(true));
  });

  it("marks what's listed as read, and no more", async () => {
    const { user, pick, item } = await setup();
    await pick("Tram Notes");
    await user.click(screen.getByRole("button", { name: "Mark all as read" }));
    await waitFor(async () => expect((await item(NIGHT))?.data.read).toBe(true));
    expect((await item(GARLIC))?.data.read).not.toBe(true);
    expect(screen.getByRole("button", { name: "Mark all as read" })).toBeDisabled();
  });

  it("subscribes to a feed, for the device to fetch", async () => {
    const { backend, user } = await setup([]);
    expect(screen.getByText(/turn on Sync feeds/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "Subscribe to a feed" }));
    const field = screen.getByRole("textbox", { name: "Address" });
    await user.type(field, "not an address{Enter}");
    expect(await screen.findByText("That doesn't look like a web address.")).toBeVisible();
    await user.clear(field);
    await user.type(field, "tram.example/feed.xml{Enter}");
    expect(await screen.findByText(/hasn't fetched this feed yet/)).toBeVisible();
    const [feed] = (await backend.feeds()).feeds;
    expect(feed.data).toEqual({ url: "https://tram.example/feed.xml" });
    await user.click(screen.getByRole("button", { name: "Subscribe to a feed" }));
    await user.type(screen.getByRole("textbox", { name: "Address" }), "http://tram.example/feed.xml/{Enter}");
    expect(await screen.findByText("You already follow tram.example/feed.xml.")).toBeVisible();
    // The device has fetched it.
    act(() => backend.receive(feed.id, { title: "Tram Notes" }));
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await screen.findByText("Nothing here yet.")).toBeVisible();
  });

  it("unsubscribes, and the feed's items go at once", async () => {
    const { backend, user, names, pick } = await setup();
    expect(screen.queryByRole("button", { name: "Unsubscribe" })).toBeNull();
    await pick("Tram Notes");
    await user.click(screen.getByRole("button", { name: "Unsubscribe" }));
    await user.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Unsubscribe" }));
    expect(names()).toEqual([GARLIC, FOG, "What the frost took"]);
    await waitFor(async () => expect((await backend.feeds()).feeds).toHaveLength(2));
    expect(names()).toHaveLength(3);
  });

  it("keeps what was just read as read, whatever sync brings meanwhile", async () => {
    const backend = memoryBackend(sampleFeeds(NOW), () => NOW);
    let go = () => {};
    const markItems = vi.fn(async (...args: Parameters<MemoryBackend["markItems"]>) => {
      await new Promise<void>((done) => (go = done));
      return backend.markItems(...args);
    });
    const { user, list } = await setup([], { ...backend, markItems });
    await user.click(within(list()).getByText(FOG));
    act(() => backend.receive("0193a0a0-0000-7000-b000-000000000005", { title: "Garlic, again" }));
    await act(async () => {});
    expect(screen.getByRole("button", { name: "Mark as unread" })).toBeVisible();
    await waitFor(() => expect(markItems).toHaveBeenCalled());
    await act(async () => go());
    expect(await within(list()).findByText("Garlic, again")).toBeVisible();
    expect(screen.getByRole("button", { name: "Mark as unread" })).toBeVisible();
  });

  it("says why something couldn't be saved, and shows how it is", async () => {
    const backend = memoryBackend(sampleFeeds(NOW), () => NOW);
    const markItems = vi.fn(async () => Promise.reject(new Error("the disk is full")));
    const { user, list } = await setup([], { ...backend, markItems });
    await user.click(within(list()).getByText(FOG));
    expect(await screen.findByRole("alert")).toHaveTextContent("the disk is full");
    expect(await screen.findByRole("button", { name: "Mark as read" })).toBeVisible();
  });
});
