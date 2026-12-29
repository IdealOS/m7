// What the Settings sections say: grouped counts, connections, addresses and
// the screen-sharing command.

import assert from "node:assert/strict";
import { test } from "node:test";

import { addressLine, bandName, bandOf, bandOptions, connectionLine, count, momentText, ffplayCommand, hostAddress, sshCommand, sshSummary, strayedFrom } from "../src/format.ts";

test("counts group their thousands", () => {
  assert.equal(count(0, "en-US"), "0");
  assert.equal(count(999, "en-US"), "999");
  assert.equal(count(1000, "en-US"), "1,000");
  assert.equal(count(1234567, "en-US"), "1,234,567");
  assert.equal(count(-45210, "en-US"), "-45,210");
  assert.equal(count(12345.5, "en-US"), "12,345.5", "only the whole part");
  assert.equal(count(1234567.5, "de-DE"), "1.234.567,5");
  assert.equal(count(Number.NaN, "en-US"), "NaN");
});

test("an address loses its prefix length", () => {
  assert.equal(hostAddress("192.168.86.51/24"), "192.168.86.51");
  assert.equal(hostAddress("10.0.0.2"), "10.0.0.2");
});

const home = { ssid: "Home", strength: 72, secure: true, active: true, known: true };
const cafe = { ssid: "Cafe", strength: 40, secure: false, active: false, known: false };

test("a Wi-Fi connection shows its signal, a wired one doesn't", () => {
  const wifi = { name: "Home", kind: "wifi", device: "wlan0", ip4: "192.168.86.51/24" };
  assert.equal(connectionLine(wifi, [cafe, home]), "Wi-Fi “Home” on wlan0 · signal 72%");
  assert.equal(connectionLine(wifi, []), "Wi-Fi “Home” on wlan0", "no list yet");
  assert.equal(connectionLine(wifi, [{ ...home, on_band: "5" }]), "Wi-Fi “Home” on wlan0 · 5 GHz · signal 72%");
  // A profile named apart from its network: the network the device is on.
  assert.equal(connectionLine({ ...wifi, name: "Home 1" }, [cafe, home]), "Wi-Fi “Home 1” on wlan0 · signal 72%");
  const wired = { name: "Wired connection 1", kind: "ethernet", device: "eth0" };
  assert.equal(connectionLine(wired, [home]), "Wired “Wired connection 1” on eth0");
});

test("a saved network on both bands offers them, and Automatic", () => {
  const two = { band: "2.4", strength: 63 } as const;
  const five = { band: "5", strength: 55 } as const;
  const both = { ...home, bands: [two, five] };
  assert.deepEqual(bandOptions(both), ["Automatic", "2.4 GHz", "5 GHz"]);
  assert.deepEqual(bandOptions({ ...both, known: false }), [], "not joined yet");
  assert.deepEqual(bandOptions({ ...home, bands: [two] }), [], "nothing to choose");
  assert.deepEqual(bandOptions({ ...home, bands: [two], band: "5" }), ["Automatic", "2.4 GHz", "5 GHz"], "kept to one not in range: a way back");
  assert.deepEqual(bandOptions({ ...home, bands: [two], band: "2.4" }), ["Automatic", "2.4 GHz", "5 GHz"], "kept to the only one heard: the other may be there");
  assert.deepEqual(bandOptions(both).map(bandOf), [null, "2.4", "5"]);
  assert.equal(bandName(null), "Automatic");
});

test("a network joined by the band it isn't kept to can be joined again by the one it is", () => {
  const on5 = { ...home, active: true, band: "5" } as const;
  assert.equal(strayedFrom({ ...on5, on_band: "2.4" }), "5");
  assert.equal(strayedFrom({ ...on5, on_band: "5" }), null);
  assert.equal(strayedFrom({ ...on5, on_band: "2.4", band: undefined }), null, "kept to neither");
  assert.equal(strayedFrom({ ...on5, on_band: "2.4", active: false }), null, "not joined");
});

test("the address is said to be this computer's", () => {
  assert.equal(addressLine({ name: "Home", kind: "wifi", device: "wlan0", ip4: "192.168.86.51/24" }), "This computer's address: 192.168.86.51");
  assert.equal(addressLine({ name: "Home", kind: "wifi", device: "wlan0" }), "No address yet");
});

test("the ffplay command connects to this computer's port", () => {
  assert.equal(
    ffplayCommand("192.168.86.51", 5901),
    "ffplay -probesize 32 -analyzeduration 0 -flags low_delay -framedrop -f h264 tcp://192.168.86.51:5901",
  );
});

test("the SSH command signs in to this computer's address", () => {
  assert.equal(sshCommand("root", "192.168.86.51"), "ssh root@192.168.86.51");
  assert.equal(sshCommand("root", null), "ssh root@ADDRESS", "no network yet");
});

test("SSH says what being on lets others do", () => {
  assert.match(sshSummary("off"), /^Off\./);
  assert.match(sshSummary("on"), /after a restart.*controls this whole device/);
  assert.match(sshSummary("always"), /development image/);
});

test("a moment is in the device's time zone and the app's language", () => {
  const at = new Date(2026, 11, 9, 19, 7).getTime();
  assert.equal(momentText(at, "en-US").replace(/\u202f/g, " "), "Dec 9, 2026, 7:07 PM");
  assert.equal(momentText(at, "de-DE"), "09.12.2026, 19:07");
});
