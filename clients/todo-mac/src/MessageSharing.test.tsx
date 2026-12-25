import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "./App.tsx";
import { memoryBackend } from "./backend.ts";
import type { Conversation } from "./backend.ts";
import { conversationNote, conversationTitle, matching } from "./messageSharing.ts";

const NOW = new Date(2026, 11, 24, 12).getTime();
const person = (id: string, more: Partial<Conversation> = {}): Conversation => ({
  ...{
    id,
    name: null,
    group: false,
    people: [{ address: id }],
    service: "iMessage",
    last: NOW - 60_000,
    shared: false,
  },
  ...more,
});
const KITCHEN = { key: "a1", name: "Kitchen" };
const ADA = person("+15550100001");
const CLIMBING = person("g1", {
  group: true,
  name: "Climbing",
  people: [...ADA.people, { address: "ben@example.com" }],
});

async function open(conversations = [ADA, CLIMBING]) {
  const backend = memoryBackend([], () => NOW, {}, [KITCHEN]);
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
    expect(await main.findByText("None yet")).toBeInTheDocument();
    expect(main.getByRole("switch", { name: /^\+15550100001/ })).not.toBeChecked();
    await user.click(main.getByRole("switch", { name: /Climbing/ }));
    expect(main.getByText("1 shared")).toBeInTheDocument();
    const kept = await backend.messageSharing();
    expect(kept?.conversations.filter((c) => c.shared).map((c) => c.id)).toEqual(["g1"]);
    await user.click(main.getByRole("switch", { name: /Climbing/ }));
    expect(main.getByText("None yet")).toBeInTheDocument();
    await user.click(share);
    expect(main.getAllByRole("switch")).toHaveLength(1);
  });

  it("asks which device, and follows how it goes", async () => {
    const { backend, user, main } = await open();
    await user.click(main.getByRole("switch"));
    const status = await main.findByRole("status");
    expect(status).toHaveTextContent("Choose a device");
    await user.click(main.getByRole("radio", { name: "Kitchen" }));
    expect(status).toHaveTextContent("Choose conversations below to read them there.");
    await user.click(main.getByRole("switch", { name: /Climbing/ }));
    expect(status).toHaveTextContent("The last 30 days of what you share are on Kitchen.");
    await act(async () => backend.messagesAre({ stage: "waiting" }));
    expect(status).toHaveTextContent("On Kitchen, open Settings and allow messages from this Mac.");
    await act(async () => backend.messagesAre({ stage: "looking", why: "The connection to Kitchen was lost." }));
    expect(status).toHaveTextContent("Looking for Kitchen…");
    expect(status).toHaveTextContent("The connection to Kitchen was lost.");
    await act(async () => backend.messagesAre({ stage: "join" }));
    await user.click(within(status).getByRole("button", { name: "Join your vault…" }));
    expect(await screen.findByRole("dialog", { name: "Join your vault" })).toBeInTheDocument();
  });

  it("lets a device send only once the user says so, and each device anew", async () => {
    const { backend, user, main } = await open();
    const workshop = { key: "b2", name: "Workshop" };
    await user.click(main.getByRole("switch"));
    expect(main.queryByRole("switch", { name: "Allow replies" })).not.toBeInTheDocument();
    await user.click(await main.findByRole("radio", { name: "Kitchen" }));
    const replies = () => main.getByRole("switch", { name: "Allow replies" });
    expect(replies()).not.toBeChecked();
    expect(main.getByText(/^Apps on Kitchen .* can then text people as you\.$/)).toBeInTheDocument();
    await user.click(replies());
    expect(replies()).toBeChecked();
    expect((await backend.messageSharing())?.sending).toBe("allowed");
    expect(main.queryByRole("alert")).not.toBeInTheDocument();
    await act(async () => backend.messagesAre({ found: [KITCHEN, workshop] }));
    await user.click(main.getByRole("radio", { name: "Workshop" }));
    expect(replies()).not.toBeChecked();
    await user.click(replies());
    await user.click(main.getByRole("switch", { name: "Share messages from this Mac" }));
    await user.click(main.getByRole("switch", { name: "Share messages from this Mac" }));
    expect(replies()).not.toBeChecked();
  });

  it("says so when macOS doesn't let it send", async () => {
    const { backend, user, main } = await open();
    const ask = vi.spyOn(backend, "askToSend");
    backend.messagesAre({ on: true, device: KITCHEN, sending: "refused" });
    await user.click(await main.findByRole("switch", { name: "Allow replies" }));
    expect(await main.findByRole("alert")).toHaveTextContent("then Automation, switch on Messages");
    await user.click(main.getByRole("button", { name: "Open System Settings…" }));
    expect(ask).toHaveBeenCalledOnce();
    await act(async () => backend.messagesAre({ sending: "unasked" }));
    await user.click(main.getByRole("button", { name: "Allow in macOS…" }));
    expect(ask).toHaveBeenCalledTimes(2);
    await act(async () => backend.messagesAre({ sending: "unknown" }));
    expect(main.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("says which device still has some once it's off", async () => {
    const { backend, main } = await open();
    await act(async () => backend.messagesAre({ holding: ["Kitchen"] }));
    expect(main.getByText(/Kitchen may still have messages you shared before/)).toBeInTheDocument();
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

  it("shows and finds people by name once Contacts is allowed", async () => {
    const [ada, ben] = [
      { address: ADA.id, name: "Ada Example" },
      { address: "ben@example.com", name: "Ben Sample" },
    ];
    const { backend, user, main } = await open([
      { ...ADA, people: [ada] },
      { ...CLIMBING, people: [ada, ben] },
    ]);
    backend.messagesAre({ contacts: "unasked" });
    const ask = vi.spyOn(backend, "askForNames");
    await user.click(main.getByRole("switch"));
    expect(await main.findByRole("switch", { name: /^\+15550100001/ })).toBeInTheDocument();
    expect(ask).not.toHaveBeenCalled();
    await user.click(main.getByRole("button", { name: "Show names from Contacts…" }));
    expect(ask).toHaveBeenCalledOnce();
    expect(await main.findByRole("switch", { name: /^Ada Example.*\+15550100001 · iMessage/ })).toBeInTheDocument();
    expect(main.queryByRole("button", { name: /Contacts/ })).toBeNull();
    await user.type(main.getByRole("searchbox"), "ben sam");
    expect(main.getByRole("switch", { name: /^Climbing.*Group: Ada Example, Ben Sample/ })).toBeInTheDocument();
    expect(main.queryByRole("switch", { name: /^Ada/ })).toBeNull();
  });

  it("shares all at once, less those switched off", async () => {
    const [old, ben] = [person("old", { last: NOW - 40 * 24 * 3600 * 1000 }), person("ben@example.com")];
    const { backend, user, main } = await open([ADA, ben, CLIMBING, old]);
    await user.click(main.getByRole("switch"));
    await user.click(await main.findByRole("switch", { name: /^\+15550100001/ }));
    const all = main.getByRole("switch", { name: "Share all conversations" });
    expect(all).not.toBeChecked();
    await user.click(all);
    expect(main.getByText("3 shared")).toBeInTheDocument();
    expect(main.getByRole("switch", { name: /^old/ })).toBeDisabled();
    await user.click(main.getByRole("switch", { name: /^ben/ }));
    expect(main.getByText("2 shared")).toBeInTheDocument();
    expect(main.getByRole("switch", { name: /^ben/ })).toBeEnabled();
    expect(main.queryByText(/at a time/)).toBeNull();
    await act(async () => backend.messagesAre({ over: true }));
    expect(main.getByText(/Only 2 can be shared at a time/)).toBeInTheDocument();
    await user.click(all);
    expect(main.getByText("1 shared")).toBeInTheDocument();
    expect(main.getByRole("switch", { name: /^\+15550100001/ })).toBeChecked();
    expect(main.getByRole("switch", { name: /^old/ })).toBeEnabled();
  });

  it("counts what's sent", async () => {
    const { backend, user, main } = await open();
    await user.click(main.getByRole("switch"));
    await user.click(await main.findByRole("radio", { name: "Kitchen" }));
    await act(async () => backend.messagesAre({ stage: "passing", progress: { sent: 3200, of: 20000 } }));
    expect(main.getByRole("status")).toHaveTextContent("3,200 of 20,000 sent");
  });

  it("goes by numbers if Contacts is refused", async () => {
    const { backend, user, main } = await open();
    backend.messagesAre({ contacts: "refused" });
    await user.click(main.getByRole("switch"));
    expect(await main.findByText(/People go by their numbers\./)).toBeInTheDocument();
    expect(main.queryByRole("button", { name: /Contacts/ })).toBeNull();
    expect(main.getByRole("switch", { name: /^\+15550100001/ })).toBeInTheDocument();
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
    const group = person("g2", { group: true, people: ["a", "b", "c", "d", "e"].map((address) => ({ address })) });
    expect([conversationTitle(group), conversationNote(group)]).toEqual(["a, b, c and 2 more", "Group of 6"]);
    expect(conversationTitle(person("g3", { group: true, people: [] }))).toBe("Group");
  });

  it("looks among a group's people too", () => {
    expect(matching([ADA, CLIMBING], "BEN@")).toEqual([CLIMBING]);
    expect(matching([ADA, CLIMBING], "")).toHaveLength(2);
  });
});
