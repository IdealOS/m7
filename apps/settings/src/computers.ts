// What the Mouse and Messages sections say about the user's other computers (computersd).

import type { ComputersStatus, LendingComputer } from "@idealos/sdk";

export function computersLine(s: ComputersStatus | null): string {
  if (!s) return "";
  if (!s.on) return "Off. A Mac with the Companion app can use its mouse and keyboard here once this is on.";
  if (s.problem) return `Not listening: ${s.problem}`;
  if (controllers(s).length === 0) return "On. Computers that sync with this one are listed here when they connect, for you to allow.";
  return "On. Only the computers you allow can control this one. The top bar shows when one does.";
}

export function computerLine(c: LendingComputer): string {
  if (c.controlling) return "In control now";
  return c.control ? "Allowed" : "Wants to control this computer";
}

/** Those that asked to control this one. */
export function controllers(s: ComputersStatus | null): LendingComputer[] {
  return s?.computers.filter((c) => typeof c.control === "boolean") ?? [];
}

/** Those that asked to show their messages here. */
export function messengers(s: ComputersStatus | null): LendingComputer[] {
  return s?.computers.filter((c) => typeof c.messages === "boolean") ?? [];
}

export function messagesLine(s: ComputersStatus | null): string {
  if (!s) return "";
  if (!s.messages) return "Off. Turn it on to read iMessage and SMS conversations from your Mac in Chat. You choose which ones in the Companion app on the Mac.";
  if (s.problem) return `Not listening: ${s.problem}`;
  if (messengers(s).length === 0) return "On. In the Companion app on your Mac, open Messages and choose this device. The Mac is then listed here, for you to allow.";
  return "They come over your home network, and stay on this device: they're in no backup, and don't sync. They can be read here, but not answered.";
}

export function messengerLine(c: LendingComputer): string {
  if (!c.messages) return "Wants to show its messages here";
  return c.sharing ? "Allowed, connected now" : "Allowed, not connected now";
}
