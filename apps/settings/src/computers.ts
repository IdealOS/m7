// What the Mouse section says about the user's other computers (computersd).

import type { ComputersStatus, LendingComputer } from "@idealos/sdk";

export function computersLine(s: ComputersStatus | null): string {
  if (!s) return "";
  if (!s.on) return "Off. A Mac with the Companion app can use its mouse and keyboard here once this is on.";
  if (s.problem) return `Not listening: ${s.problem}`;
  if (s.computers.length === 0) return "On. Computers that sync with this one are listed here when they connect, for you to allow.";
  return "On. Only the computers you allow can control this one. The top bar shows when one does.";
}

export function computerLine(c: LendingComputer): string {
  if (c.controlling) return "In control now";
  return c.allowed ? "Allowed" : "Wants to control this computer";
}
