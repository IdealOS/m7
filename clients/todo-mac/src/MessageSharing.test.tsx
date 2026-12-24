import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { Conversation } from "./backend.ts";
import { conversationNote, conversationTitle, matching } from "./messageSharing.ts";

const NOW = new Date(2026, 11, 24, 12).getTime();
const person = (id: string, more: Partial<Conversation> = {}): Conversation => ({
  ...{ id, name: null, group: false, people: [id], service: "iMessage", last: NOW - 60_000, shared: false },
  ...more,
});
const ADA = person("+15550100001");
const CLIMBING = person("g1", { group: true, name: "Climbing", people: [ADA.id, "ben@example.com"] });

async function open(conversations = [ADA, CLIMBING]) {
  const backend = memoryBackend([], () => NOW);
  backend.messagesAre({ conversations });
  const user = userEvent.setup({ delay: null });
  render(<App backend={backend} now={() => NOW} />);
  await user.click(await screen.findByRole("button", { name: "Messages" }));
  return { backend, user, main: within(screen.getByRole("main")) };
}

afterEach(() => void vi.useRealTimers());

describe("sharing messages", () => {
  it("shares nothing until it's on and a conversation is chosen", async () => {
    const { backend, user, main } = await open();
    const share = main.getByRole("switch", { name: "Share messages from this Mac" });
    expect(share).not.toBeChecked();
    expect(main.getAllByRole("switch")).toHaveLength(1);
    await user.click(share);
    expect(await main.findByRole("status")).toHaveTextContent("None yet");
    expect(main.getByRole("switch", { name: /^\+15550100001/ })).not.toBeChecked();
    await user.click(main.getByRole("switch", { name: /Climbing/ }));
    expect(main.getByRole("status")).toHaveTextContent("1 shared");
    const kept = await backend.messageSharing();
    expect(kept?.conversations.filter((c) => c.shared).map((c) => c.id)).toEqual(["g1"]);
    await user.click(main.getByRole("switch", { name: /Climbing/ }));
    expect(main.getByRole("status")).toHaveTextContent("None yet");
    await user.click(share);
    expect(main.getAllByRole("switch")).toHaveLength(1);
  });

  it("asks for permission, and carries on by itself once it has it", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { backend, user, main } = await open();
    backend.messagesAre({ access: "denied" });
    const ask = vi.spyOn(backend, "askForMessages");
    await user.click(main.getByRole("switch"));
    expect(await main.findByRole("status")).toHaveTextContent("macOS needs your permission");
    expect(ask).not.toHaveBeenCalled();
    await user.click(main.getByRole("button", { name: "Open System Settings…" }));
    expect(ask).toHaveBeenCalledOnce();
    backend.messagesAre({ access: "allowed" });
    await act(() => vi.advanceTimersByTimeAsync(3000));
    expect(main.getByRole("switch", { name: /Climbing/ })).toBeInTheDocument();
  });

  it("finds a conversation by a number however it's written", async () => {
    const { user, main } = await open();
    await user.click(main.getByRole("switch"));
    await user.type(await main.findByRole("searchbox"), "(555) 010-0001");
    expect(main.getByRole("switch", { name: /^\+15550100001/ })).toBeInTheDocument();
    await user.clear(main.getByRole("searchbox"));
    await user.type(main.getByRole("searchbox"), "nobody");
    expect(main.getByText("None match.")).toBeInTheDocument();
  });

  it("says so when a choice couldn't be saved", async () => {
    const { backend, user, main } = await open();
    vi.spyOn(backend, "setMessageSharing").mockRejectedValue("The disk is full");
    await user.click(main.getByRole("switch"));
    expect(await main.findByRole("alert")).toHaveTextContent("The disk is full");
    expect(main.getByRole("switch")).not.toBeChecked();
  });

  it("isn't there where there are no messages to share", async () => {
    const backend = memoryBackend();
    vi.spyOn(backend, "messageSharing").mockResolvedValue(null);
    render(<App backend={backend} />);
    expect(await screen.findByRole("button", { name: "Devices" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Messages" })).toBeNull();
  });
});

describe("what conversations are called", () => {
  it("names people, groups and nameless groups", () => {
    expect([conversationTitle(ADA), conversationNote(ADA)]).toEqual(["+15550100001", "iMessage"]);
    expect(conversationTitle(CLIMBING)).toBe("Climbing");
    expect(conversationNote(CLIMBING)).toBe("Group: +15550100001, ben@example.com");
    const group = person("g2", { group: true, people: ["a", "b", "c", "d", "e"] });
    expect([conversationTitle(group), conversationNote(group)]).toEqual(["a, b, c and 2 more", "Group of 6"]);
    expect(conversationTitle(person("g3", { group: true, people: [] }))).toBe("Group");
  });

  it("looks among a group's people too", () => {
    expect(matching([ADA, CLIMBING], "BEN@")).toEqual([CLIMBING]);
    expect(matching([ADA, CLIMBING], "")).toHaveLength(2);
  });
});
