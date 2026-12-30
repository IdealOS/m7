import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { SendingFile } from "./backend.ts";
import { fileSize } from "./sending.ts";

const file = (id: string, more: Partial<SendingFile> = {}): SendingFile => ({
  id,
  name: `${id}.pdf`,
  size: 218_000,
  at: 0,
  uploaded: false,
  ...more,
});

async function setup() {
  const backend = memoryBackend();
  await backend.join({ server: "https://backup.example.com", invite: "", recoveryCode: "", name: "mac" });
  render(<App backend={backend} />);
  return { backend, user: userEvent.setup() };
}

const rows = () => within(screen.getByRole("list", { name: "Files" })).queryAllByRole("listitem");

describe("sending files", () => {
  it("says to drop files that are over the window, then shows them on their way until they arrive", async () => {
    const { backend } = await setup();
    await screen.findByRole("button", { name: /Send Files/ });
    act(() => backend.drag("over"));
    expect(screen.getByText("Drop to send to your Ideal OS device")).toBeInTheDocument();
    act(() => backend.drag("added"));
    expect(screen.queryByText("Drop to send to your Ideal OS device")).toBeNull();
    expect(screen.getByRole("heading", { name: "Send Files" })).toBeInTheDocument();

    act(() => backend.setOutbox({ files: [file("pass"), file("map")], refused: [] }));
    expect(await screen.findAllByText(/Uploading…/)).toHaveLength(2);
    expect(screen.getByRole("button", { name: /^Send Files ?2$/ })).toBeInTheDocument();
    act(() => backend.setOutbox({ files: [file("pass", { uploaded: true }), file("map")], refused: [] }));
    expect(await screen.findByText(/waiting for your device/)).toBeInTheDocument();
    act(() => backend.setOutbox({ files: [file("map", { uploaded: true, error: "It’s damaged." })], refused: [] }));
    expect(await screen.findByText(/On your device/)).toBeInTheDocument();
    expect(screen.getByText("Not imported: It’s damaged.")).toBeInTheDocument();
    expect(rows()).toHaveLength(2);
    // Neither is waiting for anything now.
    expect(screen.getByRole("button", { name: "Send Files" })).toBeInTheDocument();
  });

  it("opens on the files that started the app", async () => {
    const backend = memoryBackend();
    backend.setOutbox({ files: [file("pass")], refused: [] });
    render(<App backend={{ ...backend, filesAdded: async () => true }} />);
    expect(await screen.findByRole("heading", { name: "Send Files" })).toBeInTheDocument();
    expect(rows()).toHaveLength(1);
  });

  it("doesn't say a file arrived when it was stopped here", async () => {
    const { backend, user } = await setup();
    await user.click(await screen.findByRole("button", { name: "Send Files" }));
    act(() => backend.setOutbox({ files: [file("pass")], refused: [] }));
    await user.click(await screen.findByRole("button", { name: "Stop sending pass.pdf" }));
    await waitFor(() => expect(rows()).toHaveLength(0));
    expect((await backend.sending()).files).toEqual([]);
  });

  it("says why files weren't added, or can't go", async () => {
    const { backend, user } = await setup();
    const pick = vi.spyOn(backend, "pickFiles");
    await user.click(await screen.findByRole("button", { name: "Send Files" }));
    await user.click(screen.getByRole("button", { name: "Add Files…" }));
    expect(pick).toHaveBeenCalledWith("files");
    act(() => backend.setOutbox({ files: [], refused: ["tool.zip isn't a kind of file."], problem: "It's full." }));
    expect(await screen.findByText("tool.zip isn't a kind of file.")).toBeInTheDocument();
    expect(screen.getByText(/Couldn’t send: It's full/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Dismiss" }));
    await waitFor(() => expect(screen.queryByText("tool.zip isn't a kind of file.")).toBeNull());
  });

  it("asks for photos or files on a phone, and says when it's fetching them", async () => {
    const wide = window.matchMedia;
    vi.spyOn(window, "matchMedia").mockImplementation((q) => Object.assign(wide(q), { matches: true }));
    const { backend, user } = await setup();
    let fetched = () => {};
    const pick = vi.spyOn(backend, "pickFiles").mockReturnValue(new Promise((done) => (fetched = done)));
    await user.click(await screen.findByRole("button", { name: "Lists" }));
    await user.click(await screen.findByRole("button", { name: "Send Files" }));
    expect(screen.queryByRole("navigation", { name: "Lists" })).toBeNull();
    expect(screen.queryByText(/Dock/)).toBeNull();
    await user.click(screen.getByRole("button", { name: "Photos…" }));
    expect(pick).toHaveBeenLastCalledWith("photos");
    expect(screen.getByRole("status")).toHaveTextContent("Getting what you picked");
    await act(async () => fetched());
    expect(screen.queryByText(/Getting what you picked/)).toBeNull();
    await user.click(screen.getByRole("button", { name: "Files…" }));
    expect(pick).toHaveBeenLastCalledWith("files");

    // Shared from another app while the lists show.
    await user.click(screen.getByRole("button", { name: "Lists" }));
    act(() => backend.drag("added"));
    expect(screen.getByRole("heading", { name: "Send Files" })).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "Lists" })).toBeNull();
    vi.restoreAllMocks();
  });

  it("gives sizes as the Finder does", () => {
    expect([12, 218_000, 1_250_000, 999_800_000].map(fileSize)).toEqual(["12 bytes", "218 KB", "1.3 MB", "1 GB"]);
  });
});
