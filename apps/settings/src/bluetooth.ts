// The Bluetooth section's wording and lists, apart from the widgets so they can
// be tested: what to say about each device, which devices go where, and
// errors in plain words.

import type { BtDevice, BtStatus } from "@idealos/sdk";

/** How long pairing may take: the device has to answer, and some are slow. */
export const PAIR_TIMEOUT_MS = 60_000;

/** A device's state, in words. */
export function deviceState(d: BtDevice): string {
  if (d.connected) return d.kind === "audio" && d.audio ? "Connected · a sound output" : "Connected";
  return d.paired ? "Not connected" : "";
}

/** What a device is, in words, for the list of devices found. */
export function kindLabel(d: BtDevice): string {
  switch (d.kind) {
    case "audio":
      return "Headphones or speaker";
    case "input":
      return "Keyboard, mouse or controller";
    case "phone":
      return "Phone";
    case "computer":
      return "Computer";
    default:
      return "";
  }
}

/** Paired devices, in btd's order (audio first, then by name). */
export function pairedDevices(s: BtStatus | null): BtDevice[] {
  return s?.devices.filter((d) => d.paired) ?? [];
}

/** Devices a scan found that aren't paired: named audio devices first (btd's order). */
export function foundDevices(s: BtStatus | null): BtDevice[] {
  return s?.devices.filter((d) => !d.paired) ?? [];
}

/** A line about the adapter. */
export function summary(s: BtStatus | null): string {
  if (!s) return "Asking the Bluetooth service…";
  if (!s.present) return "This device has no Bluetooth.";
  if (!s.powered) return "Bluetooth is off.";
  return s.scanning ? "Looking for devices…" : "Bluetooth is on.";
}

/**
 * A failed request's error, in plain words. `name` is the device's. BlueZ's
 * own words come through btd's messages ("Page Timeout", "Authentication
 * Failed"): the common ones are said plainly, others are passed on.
 */
export function errorWords(e: unknown, name: string): string {
  const message = e instanceof Error ? e.message : String(e);
  const code = typeof e === "object" && e !== null && "code" in e ? String((e as { code: unknown }).code) : "";
  const has = (...words: string[]) => words.some((w) => message.toLowerCase().includes(w.toLowerCase()));
  if (has("page timeout", "host is down", "connection timed out", "timed out", "timeout")) {
    return `${name} didn't answer. Is it nearby, and switched on?`;
  }
  if (has("authentication failed", "authentication rejected", "authentication canceled", "refused")) {
    return `${name} didn't accept pairing. Put it in pairing mode and try again.`;
  }
  if (has("pin code", "passkey")) return `${name} needs a code to pair, which Settings can't ask for yet.`;
  if (code === "not_found") return `${name} isn't nearby any more. Look for devices again.`;
  if (code === "unavailable") return has("off") ? "Bluetooth is off." : `Bluetooth isn't available: ${message}`;
  return message;
}
