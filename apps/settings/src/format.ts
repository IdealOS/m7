// Words and numbers the Settings sections show, apart from the widgets so they
// can be tested: counts with their thousands grouped, a connection in a line,
// this computer's address, and the command another computer watches a shared
// screen with.

import type { Connection as NetConnection, SshState, WifiBand, WifiNetwork } from "@idealos/sdk";
import { numberText } from "../../../sdk/src/count.ts";
import { dateFormat } from "../../../sdk/src/date.ts";

/** `12,345,678`: a count with its thousands grouped, as `locale` (the app's language without it) does. */
export function count(n: number, locale?: string): string {
  return numberText(n, locale);
}

/** `Dec 9, 2026, 7:07 PM`: a moment, short enough for a table's cell, in the device's time zone. */
export function momentText(ms: number, locale?: string): string {
  return dateFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(ms);
}

/** An IPv4 address without its prefix length: `192.168.86.51/24` is `192.168.86.51`. */
export function hostAddress(ip4: string): string {
  return ip4.split("/")[0];
}

/**
 * A connection in a line: `Wi-Fi “Home” on wlan0 · 5 GHz · signal 72%`, the band and
 * signal from the Wi-Fi network list (the network the device is on), when it's there.
 */
export function connectionLine(c: NetConnection, networks: readonly WifiNetwork[]): string {
  const wifi = c.kind === "wifi";
  const kind = wifi ? "Wi-Fi" : c.kind === "ethernet" ? "Wired" : c.kind;
  const on = networks.find((n) => n.active && n.ssid === c.name) ?? (wifi ? networks.find((n) => n.active) : undefined);
  const signal = wifi && on ? `${on.on_band ? ` · ${bandName(on.on_band)}` : ""} · signal ${on.strength}%` : "";
  return `${kind} “${c.name}” on ${c.device}${signal}`;
}

const ANY_BAND = "Automatic";

/** The band to join network `n` again by: the one it's kept to, if it's joined by
 * the other. An access point can hand over to one on another band. */
export function strayedFrom(n: WifiNetwork): WifiBand | null {
  return n.active && n.band && n.on_band && n.on_band !== n.band ? n.band : null;
}

/** The choices of band for network `n`, or none if there's nothing to choose:
 * it isn't saved, or it has one band and isn't kept to either. One kept to a
 * band offers both: while joined, only the band in use may be heard. */
export function bandOptions(n: WifiNetwork): string[] {
  const bands = n.bands ?? [];
  if (!n.known || (bands.length < 2 && !n.band)) return [];
  const all: WifiBand[] = ["2.4", "5"];
  return [ANY_BAND, ...all.filter((b) => n.band || bands.some((x) => x.band === b)).map(bandName)];
}

/** A band, for people: "5 GHz"; "Automatic" for none. */
export function bandName(band: WifiBand | null | undefined): string {
  return band ? `${band} GHz` : ANY_BAND;
}

/** The band a choice from `bandOptions` stands for. */
export function bandOf(option: string): WifiBand | null {
  return option === bandName("2.4") ? "2.4" : option === bandName("5") ? "5" : null;
}

/** What a connection's address is, said so it isn't taken for the router's. */
export function addressLine(c: NetConnection): string {
  return c.ip4 ? `This computer's address: ${hostAddress(c.ip4)}` : "No address yet";
}

/**
 * The command to watch this screen from another computer, with ffplay (part of
 * FFmpeg): the stream is raw H.264 over TCP. The flags keep its delay low; see
 * docs/spikes.md (spike F) for why each is there.
 */
export function ffplayCommand(address: string, port: number): string {
  return `ffplay -probesize 32 -analyzeduration 0 -flags low_delay -framedrop -f h264 tcp://${address}:${port}`;
}

/** The command to sign in to this computer from another one. */
export function sshCommand(user: string, address: string | null): string {
  return `ssh ${user}@${address ?? "ADDRESS"}`;
}

/** What it means that signing in over SSH is on, off or always on. */
export function sshSummary(state: SshState): string {
  if (state === "always") return "SSH is always on: this is a development image, for whoever has its key.";
  if (state === "off") return "Off. Nobody can sign in to this device from another computer.";
  if (state === "on") return "On, also after a restart. Anyone on your network with the password controls this whole device.";
  return "";
}
