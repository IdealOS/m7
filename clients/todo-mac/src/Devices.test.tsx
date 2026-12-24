import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { ControlStatus, Stage } from "./backend.ts";
import { controlLine } from "./control.ts";

const KITCHEN = { key: "a1", name: "Kitchen" };
const WORKSHOP = { key: "b2", name: "Workshop" };

async function open(devices = [KITCHEN, WORKSHOP]) {
  const backend = memoryBackend([], Date.now, {}, devices);
  const user = userEvent.setup();
  render(<App backend={backend} />);
  await user.click(await screen.findByRole("button", { name: "Devices" }));
  return { backend, user };
}

describe("sharing the mouse and keyboard", () => {
  it("is off until it's turned on, then asks which device", async () => {
    const { user } = await open();
    const share = screen.getByRole("switch", { name: "Share this Mac's mouse and keyboard" });
    expect(share).not.toBeChecked();
    expect(screen.queryByRole("status")).toBeNull();
    await user.click(share);
    expect(share).toBeChecked();
    expect(screen.getByRole("status")).toHaveTextContent("Choose a device");
    await user.click(screen.getByRole("radio", { name: "Workshop" }));
    expect(screen.getByRole("status")).toHaveTextContent("past the right edge of the screen to go to Workshop");
    await user.click(screen.getByRole("radio", { name: "Top" }));
    expect(screen.getByRole("status")).toHaveTextContent("past the top edge");
    await user.click(share);
    expect(screen.queryByRole("radio")).toBeNull();
  });

  it("follows what happens, and says why the pointer came back", async () => {
    const { backend, user } = await open();
    await user.click(screen.getByRole("switch"));
    await user.click(screen.getByRole("radio", { name: "Kitchen" }));
    act(() => backend.controlIs({ stage: "waiting" }));
    expect(screen.getByRole("status")).toHaveTextContent("On Kitchen, open Settings, then Mouse, and allow this Mac.");
    act(() => backend.controlIs({ stage: "ready", why: "The device stopped answering." }));
    expect(screen.getByRole("status")).toHaveTextContent("The device stopped answering.");
  });

  it("shows where to give permission", async () => {
    const { backend, user } = await open();
    const ask = vi.spyOn(backend, "askForControl");
    await user.click(screen.getByRole("switch"));
    act(() => backend.controlIs({ stage: "permission" }));
    expect(ask).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Open System Settings…" }));
    expect(ask).toHaveBeenCalledOnce();
  });

  it("offers to join the vault first", async () => {
    const { backend, user } = await open();
    await user.click(screen.getByRole("switch"));
    act(() => backend.controlIs({ stage: "join" }));
    await user.click(within(screen.getByRole("status")).getByRole("button", { name: "Join your vault…" }));
    expect(await screen.findByRole("dialog", { name: "Join your vault" })).toBeInTheDocument();
  });

  it("warns of a device with another key, and lets it be chosen again", async () => {
    const { backend, user } = await open();
    const set = vi.spyOn(backend, "setControl");
    await user.click(screen.getByRole("switch"));
    act(() => backend.controlIs({ stage: "changed", device: { key: "old", name: "Kitchen" } }));
    expect(screen.getByRole("status")).toHaveTextContent("Kitchen isn't the device it was");
    expect(screen.getByRole("radio", { name: /not found/ })).toBeDisabled();
    await user.click(screen.getByRole("radio", { name: /has a different key/ }));
    expect(set).toHaveBeenLastCalledWith({ device: "a1" });
  });

  it("says what went wrong when a choice couldn't be kept", async () => {
    const { backend, user } = await open();
    vi.spyOn(backend, "setControl").mockRejectedValue("the disk is full");
    await user.click(screen.getByRole("switch"));
    expect(await screen.findByRole("alert")).toHaveTextContent("the disk is full");
  });

  it("isn't there without a mouse and keyboard to share", async () => {
    const backend = memoryBackend();
    render(<App backend={{ ...backend, control: async () => null }} />);
    await screen.findByRole("button", { name: "Notes" });
    expect(screen.queryByRole("button", { name: "Devices" })).toBeNull();
  });

  it("has words for every stage", () => {
    const stages: Stage[] = [
      "join",
      "permission",
      "looking",
      "choose",
      "connecting",
      "waiting",
      "ready",
      "controlling",
      "changed",
      "refused",
    ];
    const said = stages.map((stage) => controlLine({ on: true, edge: "right", found: [], stage }).title);
    expect(new Set(said).size).toBe(stages.length);
  });
});

it("isn't put back by an answer that's older than the news", async () => {
  const backend = memoryBackend();
  let answer = () => {};
  const old: ControlStatus = { on: false, edge: "right", found: [], stage: "off" };
  const slow = new Promise<ControlStatus>((done) => (answer = () => done(old)));
  render(<App backend={{ ...backend, control: () => slow }} />);
  act(() => backend.controlIs({ on: true, stage: "looking" }));
  await userEvent.click(await screen.findByRole("button", { name: "Devices" }));
  await act(async () => answer());
  expect(screen.getByRole("switch")).toBeChecked();
});
