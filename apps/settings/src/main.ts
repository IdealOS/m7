// Settings: the network (through netd) and screen sharing (through the
// compositor), Bluetooth devices (through btd), what apps may do (through
// permd), the display and the desktop's
// background (through the compositor), sound (through audiod), how far back
// mail is kept (through maild), storage (the
// database and its cached pictures), the mouse and keyboard (through the compositor),
// backups to a USB drive and to a backup server
// (through backupd) and about.
//
// Each section loads when it's shown. The network, Bluetooth and backup sections follow
// their service's status live; the rest refresh each time they're opened.

import {
  byteText,
  countText,
  AUDIO_ALARMS_AT_ZERO_KEY,
  AUDIO_AUTO_SWITCH_KEY,
  AUDIO_LEVELING_KEY,
  AUDIO_INPUT_KEY,
  AUDIO_OUTPUT_KEY,
  AUDIO_SERVICE,
  BLUETOOTH_SERVICE,
  button,
  datePicker,
  db,
  findAction,
  MAIL_LOGIN_TIMEOUT_SECS,
  MAIL_SERVICE,
  dialog,
  each,
  effect,
  listControl,
  grid,
  hstack,
  icon,
  label,
  onCleanup,
  openWindow,
  progressBar,
  request,
  scroll,
  select,
  setClipboard,
  signal,
  slider,
  split,
  stream,
  textControl,
  textField,
  toggle,
  vstack,
  untrack,
  table,
  nextSort,
  virtualList,
  type AboutResult,
  type AppAction,
  type Column,
  type Sort,
  type AudioStatus,
  type AuditEntry,
  type BackedUp,
  type BackupInfo,
  type BackupStatus,
  type BackupsResult,
  type BackfillParams,
  type BtDevice,
  type BtStatus,
  type Drive,
  type Grant,
  type InfoResult,
  type OffsiteBackedUp,
  type OffsiteSetUp,
  type OffsiteStatus,
  type SyncRun,
  type SyncStatus,
  type NetStatus,
  type NetworksResult,
  type InputsResult,
  type OutputDevice,
  type OutputsResult,
  type RestorePointInfo,
  type RestorePointsResult,
  type TakeRestorePointResult,
  type WentBack,
  dateTimeText,
  type Place as FoundPlace,
  type PlaceSearchResult,
  type Weather,
  WEATHER_SERVICE,
  opens,
  type ScreenInfo,
  type ShareStatus,
  type CacheUsageResult,
  type Space,
  type StatsResult,
  type UsageResult,
  type UiNode,
  type WifiBand,
  type WifiNetwork,
  type AppWindow,
} from "moxonkit";
import { deviceState, errorWords, foundDevices, kindLabel, PAIR_TIMEOUT_MS, pairedDevices, summary } from "./bluetooth.ts";
import { desktopSection } from "./desktop.ts";
import { coloursSection } from "./palettes.ts";
import { NIGHT_KEY } from "./night.ts";
import { nightShift } from "./night-part.ts";
import { panelPart } from "./panel-part.ts";
import { rowTotal, usageRows } from "./storage.ts";
import {
  CANDY_CANE_KEY,
  COLOR_CORRECTION_KEY,
  correctionNote,
  GPU_OVERLAP_KEY,
  gpuOverlapOn,
  BACKGROUND_PLANE_KEY,
  backgroundPlaneOn,
  MINIMIZE_CHOICES,
  MINIMIZE_EFFECT_KEY,
  minimizeEffect,
  FONT_WEIGHT_KEY,
  FONT_WEIGHT_STEP,
  MAX_FONT_WEIGHT,
  MAX_TEXT_WEIGHT,
  MIN_FONT_WEIGHT,
  fontWeightOf,
  shadowsOn,
  TEXT_WEIGHT_KEY,
  textWeightLabel,
  textWeightOf,
  DEFAULT_IDLE_SLEEP_MINUTES,
  IDLE_SLEEP_KEY,
  SLEEP_AFTER_KEY,
  sleepOptions,
  SLEEP_CHOICES,
  sleepFrom,
  sleepLabel,
  sleepMinutes,
  WINDOW_SHADOWS_KEY,
  BRIGHTNESS_KEY,
  GAMMA_KEY,
} from "./display.ts";
import { remoteLogin } from "./remote-login-part.ts";
import { builtFrom, displayLine, sortPrograms, stampLine } from "./about.ts";
import { addressLine, bandName, bandOf, bandOptions, connectionLine, count, ffplayCommand, hostAddress, momentText, strayedFrom } from "./format.ts";
import { type ErrorsByKey, withError } from "./errors.ts";
import { FIRST_POINTS, wentBackLine } from "./restore-points.ts";
import {
  delayLabel,
  pointerAccelerates,
  pointerAcceleration,
  pointerSpeed,
  pointerSpeedLabel,
  POINTER_SPEED_MAX,
  POINTER_SPEED_MIN,
  rateLabel,
  repeatDelay,
  repeatRate,
  REPEAT_DELAY_MAX,
  REPEAT_DELAY_MIN,
  REPEAT_RATE_MAX,
  REPEAT_RATE_MIN,
  scrollSpeed,
  SCROLL_SPEED_MAX,
  SCROLL_SPEED_MIN,
  speedLabel,
  TAP_TO_CLICK_KEY,
  tapClicks,
} from "./input.ts";
import { latestOnly } from "./latest.ts";
import { settingWriter } from "./saver.ts";
import { printersSection } from "./printers.ts";
import { serversSection } from "./servers.ts";
import {
  choiceParams,
  dayFromIso,
  dayIso,
  keepFrom,
  keepLabel,
  keepOptions,
  signInLabel,
  signInProblem,
  storedLine,
} from "./mail.ts";
import {
  cityOf,
  detailsLine,
  FAHRENHEIT_KEY,
  fahrenheitFor,
  LOCATION_KEY,
  offsetsLine,
  type Place,
  placeFound,
  placeFrom,
  placeLine,
  placeOf,
  searchZones,
  TIME_ZONE_KEY,
  typedPlace,
  zoneLine,
  weatherIcon,
  weatherLine,
  zoneNamed,
} from "./datetime.ts";
import { chatSection } from "./chat-part.ts";
import { computersPart } from "./computers-part.ts";
import { mailOptions } from "./mail-options.ts";
import { BLOCK_ADS_KEY, blocksAds } from "./web.ts";
import { LANGUAGE_KEY, languageFrom, languageLabel, languageOf, languageOptions, samples } from "./language.ts";
import { codeWords, lastLine, backupPlaceLine, limitFrom, limitLabel, LIMITS, progressLine, kindSyncs, recoveryCodeText, SYNC_KINDS, syncChange, syncLine, typedBackProblem } from "./offsite.ts";
import {
  chosenDevice,
  inputChoices,
  inputNote,
  LEVELINGS,
  levelingFrom,
  levelingLabel,
  levelingOf,
  outputChoices,
  type Microphone,
  type SoundChoice,
} from "./sound.ts";
import { keymapPart, shortcutSearch } from "./keyboard.ts";
import { appDetail, appRows, removeWarning, type AppRow } from "./apps.ts";
import { SECTIONS, sectionFor, type Section } from "./sections.ts";
import { live } from "./live.ts";


/** Each section's icon in the sidebar (Lucide's names). */
const SECTION_ICONS: Record<Section, string> = {
  Network: "wifi",
  Bluetooth: "bluetooth",
  Printers: "printer",
  Apps: "layout-grid",
  Permissions: "shield-check",
  Display: "monitor",
  Desktop: "image",
  Colours: "palette",
  Sound: "volume-2",
  Mouse: "mouse",
  Keyboard: "keyboard",
  "Date & Time": "clock",
  Language: "languages",
  Location: "map-pin",
  Web: "globe",
  Mail: "mail",
  Chat: "messages-square",
  Storage: "hard-drive",
  Backup: "archive",
  Servers: "server",
  About: "info",
};
/** A sidebar row's height, in logical pixels. */
const NAV_ROW = 32;

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Run `load` each time a section is shown (so it shows fresh numbers). */
function whenShown(shown: () => boolean, load: () => unknown): void {
  effect(() => {
    if (shown()) untrack(() => void load());
  });
}

function heading(text: string): UiNode {
  return label({ text, size: 18, weight: "bold" });
}

function subheading(text: string): UiNode {
  return vstack({ padding: [8, 0, 0, 0] }, label({ text, weight: "bold", size: 14 }));
}

function muted(text: string | (() => string)): UiNode {
  return label({ text, color: "$muted", size: 13 });
}

/** A muted line that takes no room while it has nothing to say. */
function note(text: () => string): UiNode {
  return label({ text, color: "$muted", size: 13, hidden: () => text() === "" });
}

/** A setting's document, as `db.live` gives it. */
type SettingDoc = { id: string; data: { key?: unknown; value?: unknown } };

/**
 * Saving settings, with each one's error shown beside its control (with
 * `errorFor(key)` placed right under it), so a failed switch says so where it
 * was flipped rather than at the bottom of the section.
 */
function settingSaver(setting: (key: string) => SettingDoc | undefined) {
  const [errors, setErrors] = signal<ErrorsByKey>({});
  const setError = (key: string, text: string) => setErrors(withError(untrack(errors), key, text));
  const write = settingWriter(
    setting,
    (id, value) => db.update(id, { value }),
    (key, value) => db.put("Setting", { key, value }),
  );
  const save = async (key: string, value: unknown) => {
    try {
      await write(key, value);
      setError(key, "");
    } catch (e) {
      setError(key, `Couldn't save this: ${errorText(e)}`);
    }
  };
  const errorFor = (key: string): UiNode =>
    label({ text: () => errors()[key] ?? "", color: "$danger", size: 13, hidden: () => errors()[key] === undefined });
  return { save, errorFor };
}

const bytes = (n: number) => byteText(n, { base: 1024, decimals: "one", to: "GB" });

/** `Memory: 3.7 GB, 2.4 GB free`; no free part where it isn't known (0). */
function spaceLine(what: string, s: Space): string {
  return `${what}: ${bytes(s.total)}${s.free > 0 ? `, ${bytes(s.free)} free` : ""}`;
}

/** A grant, in words (as permd describes rules). */
function describe(g: Grant): string {
  if ("capability" in g) {
    const c = g.capability;
    if (c === "network") return "use the network";
    if (c === "clipboard") return "read what you copy";
    if (c === "permissions") return "change what other apps may do";
    if (c === "storage") return "see how much is stored, and make backups";
    if (c === "inspect") return "see and change what's in every app's windows";
    if (c === "inspect_logs") return "read what every app prints to its logs";
    if (c === "inspect_data") return "read every app's documents, as each app sees them";
    if (c === "inspect_bus") return "see the messages every app sends and gets";
    if (c === "share") return "share your screen with other computers";
    if (c === "remote_login") return "let people sign in to this device over SSH";
    if (c === "service:pty") return "run commands with full access to this device";
    if (c === "service:net") return "change your network connections";
    if (c === "printers") return "see and cancel what every app prints";
    if (c === "wakeups") return "see when every app has asked to be woken";
    if (c === "history") return "see and undo every change made in any app";
    if (c === "microphone") return "listen with your microphone";
    if (c === "service:print") return "print, when you press Print";
    if (c === "service:bluetooth") return "pair and connect Bluetooth devices";
    return c.startsWith("service:") ? `use the ${c.slice(8)} service` : c;
  }
  const verbs = new Set<string>();
  if (g.access.includes("read") || g.access.includes("write")) verbs.add("read");
  if (g.access.includes("write")) verbs.add("change");
  if (g.access.includes("create")) verbs.add("add");
  const what = g.type === "*" ? "all documents" : `${g.type} documents`;
  const filter = g.filter && Object.keys(g.filter).length > 0 ? ` matching ${JSON.stringify(g.filter)}` : "";
  return `${[...verbs].join(", ")} ${what}${filter}`;
}

// --- Network ---------------------------------------------------------------

function network(): UiNode {
  const [status, setStatus] = signal<NetStatus | null>(null);
  const [networks, setNetworks] = signal<WifiNetwork[]>([]);
  const [message, setMessage] = signal("");
  const [joining, setJoining] = signal<string | null>(null);
  const [password, setPassword] = signal("");
  onCleanup(stream<NetStatus>("net", "watch", null, setStatus, (e) => e && setMessage(`netd: ${e.message}`)));
  /** This computer's address, for commands to run on another one. */
  const ipAddress = () => {
    const ip = status()?.connections.find((c) => c.ip4)?.ip4;
    return ip ? hostAddress(ip) : null;
  };

  const scan = async (rescan: boolean, keepMessage = false) => {
    if (!keepMessage) setMessage(rescan ? "Scanning…" : "");
    try {
      setNetworks((await request<NetworksResult>("net", "networks", { rescan })).networks);
      if (!keepMessage) setMessage("");
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const join = async (ssid: string, pass?: string) => {
    setMessage(`Joining ${ssid}…`);
    try {
      await request("net", "connect", pass === undefined ? { ssid } : { ssid, password: pass }, { timeoutMs: 75_000 });
      setMessage(`Joined ${ssid}.`);
    } catch (e) {
      setMessage(errorText(e));
    }
    void scan(false);
  };
  const chooseBand = async (n: WifiNetwork, band: WifiBand | null) => {
    setMessage(n.active ? `Joining ${n.ssid} again…` : "");
    // Shown as chosen meanwhile; the list read afterwards says how it went.
    setNetworks((all) => all.map((x) => (x.ssid === n.ssid ? { ...x, band } : x)));
    try {
      // Long enough to fail to join and then go back.
      await request("net", "set_band", { ssid: n.ssid, band }, { timeoutMs: 150_000 });
      setMessage("");
    } catch (e) {
      setMessage(errorText(e));
    }
    await scan(false, true);
  };
  const act = async (method: string, params: unknown) => {
    try {
      await request("net", method, params);
    } catch (e) {
      setMessage(errorText(e));
    }
    void scan(false);
  };
  void scan(false);

  const summary = () => {
    const s = status();
    if (!s) return "Asking netd…";
    if (s.state === "unavailable") return "No network manager is running.";
    return `${s.state[0].toUpperCase()}${s.state.slice(1)}`;
  };
  return vstack(
    { gap: 12 },
    heading("Network"),
    label({ text: summary }),
    each(
      () => status()?.connections ?? [],
      (c) => `${c.device}/${c.name}`,
      (c) => vstack({ gap: 2 }, label({ text: () => connectionLine(c(), networks()) }), muted(() => addressLine(c()))),
      { gap: 8 },
    ),
    hstack(
      { gap: 12, align: "center", hidden: () => !status()?.wifi_present },
      toggle({ label: "Wi-Fi", checked: () => status()?.wifi_enabled ?? false, onChange: (on) => void act("set_wifi", { enabled: on }) }),
      button({ label: "Scan", onClick: () => void scan(true) }),
    ),
    muted(message),
    each(
      networks,
      (n) => n.ssid,
      (n) =>
        vstack(
          { gap: 6 },
          hstack(
            { gap: 10, align: "center" },
            label({ text: () => n().ssid, w: 180 }),
            muted(() => `${n().strength}%${n().secure ? " · secured" : ""}${n().active ? " · connected" : n().known ? " · saved" : ""}`),
            button({
              label: () => (n().active ? "Disconnect" : "Join"),
              onClick: () => {
                const it = n();
                if (it.active) void act("disconnect", null);
                else if (it.secure && !it.known) {
                  setPassword("");
                  setJoining(it.ssid);
                } else void join(it.ssid);
              },
            }),
            button({ label: "Forget", hidden: () => !n().known, onClick: () => void act("forget", { ssid: n().ssid }) }),
          ),
          // One name on both bands: which to use.
          hstack(
            { gap: 10, align: "center", hidden: () => bandOptions(n()).length === 0 },
            label({ text: "Band", w: 180, color: "$muted" }),
            select({
              options: () => bandOptions(n()),
              value: () => bandName(n().band),
              onChange: (option) => void chooseBand(n(), bandOf(option)),
            }),
            button({
              label: () => `Rejoin on ${bandName(strayedFrom(n()))}`,
              hidden: () => strayedFrom(n()) === null,
              onClick: () => void chooseBand(n(), strayedFrom(n())),
            }),
          ),
        ),
      { gap: 6 },
    ),
    dialog(
      { hidden: () => joining() === null, onCancel: () => setJoining(null), gap: 10, padding: 16 },
      label({ text: () => `Join “${joining() ?? ""}”`, size: 16, weight: "bold" }),
      textField({
        placeholder: "Password",
        secret: true,
        value: password,
        onChange: setPassword,
        onSubmit: () => {
          const ssid = joining();
          setJoining(null);
          if (ssid) void join(ssid, password());
        },
        w: 260,
      }),
      hstack(
        { gap: 8 },
        button({ label: "Cancel", onClick: () => setJoining(null) }),
        button({
          label: "Join",
          onClick: () => {
            const ssid = joining();
            setJoining(null);
            if (ssid) void join(ssid, password());
          },
        }),
      ),
    ),
    screenSharing(ipAddress),
    remoteLogin(ipAddress),
  );
}

// --- Bluetooth -------------------------------------------------------------

function bluetoothSection(shown: () => boolean): UiNode {
  const [status, setStatus] = signal<BtStatus | null>(null);
  const [message, setMessage] = signal("");
  // The "Add device" part: open, and the device being paired, if any.
  const [adding, setAdding] = signal(false);
  const [pairing, setPairing] = signal<string | null>(null);
  const stop = stream<BtStatus>(BLUETOOTH_SERVICE, "watch", null, setStatus, (e) => e && setMessage(errorWords(e, "Bluetooth")));
  onCleanup(stop);

  const act = async (method: string, d: BtDevice) => {
    setMessage("");
    try {
      await request(BLUETOOTH_SERVICE, method, { address: d.address }, { timeoutMs: PAIR_TIMEOUT_MS });
    } catch (e) {
      setMessage(errorWords(e, d.name));
    }
  };
  const scan = async (on: boolean) => {
    try {
      await request(BLUETOOTH_SERVICE, "scan", { on });
    } catch (e) {
      setMessage(errorWords(e, "Bluetooth"));
    }
  };
  const pair = async (d: BtDevice) => {
    setPairing(d.address);
    setMessage(`Pairing with ${d.name}…`);
    try {
      await request(BLUETOOTH_SERVICE, "pair", { address: d.address }, { timeoutMs: PAIR_TIMEOUT_MS });
      setMessage(`Paired with ${d.name}.`);
      setAdding(false);
      void scan(false);
    } catch (e) {
      setMessage(errorWords(e, d.name));
    }
    setPairing(null);
  };
  const openAdding = (open: boolean) => {
    setAdding(open);
    void scan(open);
  };
  // Leaving the section stops a scan it started.
  effect(() => {
    if (!shown() && untrack(adding)) untrack(() => openAdding(false));
  });
  const on = () => status()?.powered ?? false;

  return vstack(
    { gap: 12, hidden: () => !shown() },
    heading("Bluetooth"),
    hstack(
      { gap: 12, align: "center", hidden: () => !status()?.present },
      toggle({
        label: "Bluetooth",
        checked: on,
        onChange: (v) =>
          void request(BLUETOOTH_SERVICE, "power", { on: v }).catch((e: unknown) => setMessage(errorWords(e, "Bluetooth"))),
      }),
    ),
    muted(() => summary(status())),
    label({ text: "My devices", weight: "bold", size: 14, hidden: () => !on() }),
    note(() => (on() && pairedDevices(status()).length === 0 ? "No devices paired yet." : "")),
    each(
      () => (on() ? pairedDevices(status()) : []),
      (d) => d.address,
      (d) =>
        hstack(
          { gap: 10, align: "center" },
          vstack({ gap: 2, w: 260 }, label({ text: () => d().name }), muted(() => deviceState(d()))),
          button({
            label: () => (d().connected ? "Disconnect" : "Connect"),
            onClick: () => void act(d().connected ? "disconnect" : "connect", d()),
          }),
          button({ label: "Forget", onClick: () => void act("forget", d()) }),
        ),
      { gap: 8 },
    ),
    button({ label: "Add device…", hidden: () => !on() || adding(), onClick: () => openAdding(true) }),
    vstack(
      { gap: 8, hidden: () => !on() || !adding() },
      label({ text: "Add a device", weight: "bold", size: 14 }),
      muted("Put it in pairing mode. For AirPods: open the case's lid, then hold the button on its back until the light flashes white. For most headphones: hold the power button until a light flashes."),
      note(() => (!status()?.scanning && foundDevices(status()).length === 0 ? "Nothing found yet." : "")),
      each(
        () => foundDevices(status()),
        (d) => d.address,
        (d) =>
          hstack(
            { gap: 10, align: "center" },
            vstack({ gap: 2, w: 260 }, label({ text: () => d().name }), muted(() => kindLabel(d()))),
            button({ label: "Pair", hidden: () => pairing() !== null, onClick: () => void pair(d()) }),
            note(() => (pairing() === d().address ? "Pairing…" : "")),
          ),
        { gap: 6 },
      ),
      hstack(
        { gap: 8 },
        button({ label: "Look again", hidden: () => status()?.scanning ?? false, onClick: () => void scan(true) }),
        button({ label: "Done", onClick: () => openAdding(false) }),
      ),
    ),
    note(message),
  );
}

// --- Apps ----------------------------------------------------------------------

/** The installed apps, each with a button to remove it unless it came with the system. */
function appsSection(shown: () => boolean): UiNode {
  // Followed live: a removed app's row goes when its document does.
  const apps = live({ type: "App", limit: 500 });
  const [confirm, setConfirm] = signal<AppRow | null>(null);
  const [message, setMessage] = signal("");
  const remove = async (row: AppRow) => {
    try {
      // Session stops it and has it removed: an app may not do either itself.
      await request("session", "uninstall", { app: row.id });
      setMessage(`Removing ${row.name}…`);
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Apps"),
    muted("The apps on this device. Those you added can be removed; their documents stay."),
    each(
      () => appRows(apps()),
      (a) => a.id,
      (a) =>
        hstack(
          { gap: 10, align: "center" },
          vstack({ gap: 2, grow: 1 }, label({ text: () => a().name, weight: "bold" }), muted(() => appDetail(a()))),
          button({ label: "Remove…", hidden: () => !a().removable, onClick: () => setConfirm(a()) }),
        ),
      { gap: 8 },
    ),
    note(message),
    dialog(
      { hidden: () => confirm() === null, onCancel: () => setConfirm(null), gap: 10, padding: 16, w: 440 },
      label({ text: () => `Remove ${confirm()?.name ?? ""}?`, size: 16, weight: "bold" }),
      muted(() => {
        const c = confirm();
        return c ? removeWarning(c) : "";
      }),
      hstack(
        { gap: 8 },
        button({ label: "Cancel", onClick: () => setConfirm(null) }),
        button({
          label: "Remove",
          onClick: () => {
            const c = confirm();
            setConfirm(null);
            if (c) void remove(c);
          },
        }),
      ),
    ),
  );
}

// --- Permissions -------------------------------------------------------------

function permissionsSection(shown: () => boolean): UiNode {
  const [grants, setGrants] = signal<Grant[]>([]);
  const [audit, setAudit] = signal<AuditEntry[]>([]);
  const [names, setNames] = signal<Record<string, string>>({});
  const [message, setMessage] = signal("");
  const refresh = async () => {
    try {
      setGrants((await request<{ grants: Grant[] }>("perm", "grants", {})).grants);
      setAudit((await request<{ entries: AuditEntry[] }>("perm", "audit", { limit: 20 })).entries);
      const apps = await db.query({ type: "App", limit: 500 });
      setNames(Object.fromEntries(apps.map((a) => [String(a.data.id), String(a.data.name)])));
      setMessage("");
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const name = (app: string) => names()[app] ?? app;
  whenShown(shown, refresh);
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Permissions"),
    muted("What each app may do. Apps always have the documents they made."),
    muted(message),
    each(
      grants,
      (g) => String(g.id),
      (g) =>
        hstack(
          { gap: 10, align: "center" },
          label({ text: () => name(g().app), w: 140, weight: "bold" }),
          label({ text: () => describe(g()), grow: 1 }),
          button({
            label: "Revoke",
            onClick: async () => {
              try {
                await request("perm", "revoke", { ids: [g().id] });
              } catch (e) {
                setMessage(errorText(e));
              }
              void refresh();
            },
          }),
        ),
      { gap: 6 },
    ),
    label({ text: "Recent changes", weight: "bold", size: 14 }),
    each(
      audit,
      (a) => String(a.id),
      (a) => muted(() => `${momentText(a().at)}  ${a().action} ${name(a().app)}: ${describe(a().rule as Grant)} (by ${a().by})`),
      { gap: 2 },
    ),
  );
}

// --- Display, Storage, About ---------------------------------------------------

/** The settings the compositor follows: the light or dark theme, reduce motion,
 * window shadows (`WINDOW_SHADOWS_KEY`), candy-cane title bars (`CANDY_CANE_KEY`), how long
 * before the display sleeps by itself (`SLEEP_AFTER_KEY`), Night Shift (`NIGHT_KEY`), and whether windows are drawn
 * into buffers of their own. */
const THEME_KEY = "appearance.theme";
const MOTION_KEY = "appearance.reduce_motion";
const BUFFERED_KEY = "display.buffered_windows";
/** How the buffered compositor works, to compare: both off unless chosen. */
const OPAQUE_KEY = "display.buffered_opaque";
const DIRECT_RESIZE_KEY = "display.buffered_direct_resize";

function displaySection(shown: () => boolean): UiNode {
  const [screen, setScreen] = signal<ScreenInfo | null>(null);
  const idleMinutes = () => sleepMinutes(setting(IDLE_SLEEP_KEY)?.data.value, DEFAULT_IDLE_SLEEP_MINUTES);
  const load = () => request<ScreenInfo>("compositor", "screen", null).then(setScreen, () => {});
  whenShown(shown, load);
  // The appearance settings, followed live (the compositor follows the same documents).
  const settings = live({
    type: "Setting",
    where: {
      key: {
        $in: [
          THEME_KEY,
          MOTION_KEY,
          MINIMIZE_EFFECT_KEY,
          WINDOW_SHADOWS_KEY,
          TEXT_WEIGHT_KEY,
          FONT_WEIGHT_KEY,
          CANDY_CANE_KEY,
          IDLE_SLEEP_KEY,
          SLEEP_AFTER_KEY,
          NIGHT_KEY,
          BRIGHTNESS_KEY,
          GAMMA_KEY,
          COLOR_CORRECTION_KEY,
          BUFFERED_KEY,
          OPAQUE_KEY,
          DIRECT_RESIZE_KEY,
          GPU_OVERLAP_KEY,
          BACKGROUND_PLANE_KEY,
        ],
      },
    },
  });
  const setting = (key: string) => settings().find((d) => d.data.key === key);
  const dark = () => setting(THEME_KEY)?.data.value === "dark";
  const still = () => setting(MOTION_KEY)?.data.value === true;
  const fontWeight = () => fontWeightOf(setting(FONT_WEIGHT_KEY)?.data.value);
  const buffered = () => setting(BUFFERED_KEY)?.data.value === true;
  const on = (key: string) => () => setting(key)?.data.value === true;
  const { save, errorFor } = settingSaver(setting);
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Display"),
    label({ text: () => (screen() ? `${screen()!.width} × ${screen()!.height} (logical pixels)` : "…") }),
    muted(() => (screen() ? `Workspace ${screen()!.workspace} of ${screen()!.workspaces}` : "")),
    toggle({ label: "Dark theme", checked: dark, onChange: (on) => void save(THEME_KEY, on ? "dark" : "light") }),
    errorFor(THEME_KEY),
    muted("Every app follows the theme, apart from colours an app sets itself."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Text weight", w: 90 }),
      muted("Normal"),
      slider({
        min: 0,
        max: MAX_TEXT_WEIGHT,
        step: 0.1,
        w: 220,
        value: () => textWeightOf(setting(TEXT_WEIGHT_KEY)?.data.value),
        onChange: (v) => void save(TEXT_WEIGHT_KEY, Math.round(v * 100) / 100),
      }),
      muted("Heavier"),
      muted(() => textWeightLabel(textWeightOf(setting(TEXT_WEIGHT_KEY)?.data.value))),
    ),
    errorFor(TEXT_WEIGHT_KEY),
    muted("Darkens the edges of dark text on a light background. Nothing moves, and light text hardly changes."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Font weight", w: 90 }),
      muted("Lighter"),
      slider({
        min: MIN_FONT_WEIGHT,
        max: MAX_FONT_WEIGHT,
        step: FONT_WEIGHT_STEP,
        w: 220,
        value: fontWeight,
        onChange: (v) => {
          const weight = fontWeightOf(v);
          if (weight !== fontWeight()) void save(FONT_WEIGHT_KEY, weight);
        },
      }),
      muted("Bolder"),
      muted(() => `${fontWeight()}`),
    ),
    errorFor(FONT_WEIGHT_KEY),
    muted("Changes the letters' own shapes and widths, so lines may break elsewhere. 400 is normal. Code and terminals stay as they are."),
    toggle({ label: "Reduce motion", checked: still, onChange: (on) => void save(MOTION_KEY, on) }),
    errorFor(MOTION_KEY),
    muted("Things change at once instead of sliding and fading."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Minimize with", w: 90 }),
      select({
        options: MINIMIZE_CHOICES.map(([, l]) => l),
        value: () => {
          const how = minimizeEffect(setting(MINIMIZE_EFFECT_KEY)?.data.value);
          return MINIMIZE_CHOICES.find(([v]) => v === how)![1];
        },
        onChange: (l) => {
          const choice = MINIMIZE_CHOICES.find(([, label]) => label === l);
          if (choice) void save(MINIMIZE_EFFECT_KEY, choice[0]);
        },
      }),
    ),
    errorFor(MINIMIZE_EFFECT_KEY),
    muted("How a window goes into its entry in the top bar: shrinking, or pouring in. With reduce motion on, it fades either way."),
    toggle({
      label: "Window shadows",
      checked: () => shadowsOn(setting(WINDOW_SHADOWS_KEY)),
      onChange: (on) => void save(WINDOW_SHADOWS_KEY, on),
    }),
    errorFor(WINDOW_SHADOWS_KEY),
    muted("A soft shadow under menus and each window that isn't maximized."),
    toggle({
      label: "Candy cane title bars",
      checked: on(CANDY_CANE_KEY),
      onChange: (v) => void save(CANDY_CANE_KEY, v),
    }),
    errorFor(CANDY_CANE_KEY),
    muted("Red and white stripes across every window's title bar."),
    panelPart(screen, (key) => setting(key)?.data.value, save, errorFor),
    nightShift(() => setting(NIGHT_KEY)?.data.value, save, errorFor(NIGHT_KEY)),
    // Only where the compositor drives the monitor itself, and could read what it is.
    toggle({
      label: "Correct colours for the monitor",
      checked: on(COLOR_CORRECTION_KEY),
      onChange: (v) => void save(COLOR_CORRECTION_KEY, v),
      hidden: () => !screen()?.monitor?.correctable,
    }),
    errorFor(COLOR_CORRECTION_KEY),
    muted(() => {
      const m = screen()?.monitor;
      return m ? correctionNote(m.name, m.correctable) : "";
    }),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Sleep after", w: 90 }),
      select({
        options: () => sleepOptions(sleepMinutes(setting(SLEEP_AFTER_KEY)?.data.value)),
        value: () => sleepLabel(sleepMinutes(setting(SLEEP_AFTER_KEY)?.data.value)),
        onChange: (v) => {
          const m = sleepFrom(v);
          if (m !== undefined) void save(SLEEP_AFTER_KEY, m);
        },
      }),
    ),
    errorFor(SLEEP_AFTER_KEY),
    muted("The screen turns off when the keyboard and mouse haven't been touched for this long, and comes back at the next key or mouse move. It stays on while it's being shared."),
    // Only a laptop has more than its screen to put to sleep.
    vstack(
      { gap: 10, hidden: () => !screen()?.sleeps },
      hstack(
        { gap: 10, align: "center", padding: [8, 0, 0, 0] },
        label({ text: "On battery, sleep the computer after", w: 250 }),
        select({
          options: () => sleepOptions(idleMinutes()),
          value: () => sleepLabel(idleMinutes()),
          onChange: (v) => {
            const m = sleepFrom(v);
            if (m !== undefined) void save(IDLE_SLEEP_KEY, m);
          },
        }),
      ),
      errorFor(IDLE_SLEEP_KEY),
      muted("When nobody has touched it for this long, so the battery isn't used up. It stays awake while music or a video plays, during a backup or an import, and while the screen is shared or someone is logged in from another computer. Alarms still go off."),
    ),
    toggle({ label: "Buffered windows", checked: buffered, onChange: (on) => void save(BUFFERED_KEY, on) }),
    errorFor(BUFFERED_KEY),
    muted("Each window is drawn into a buffer of its own and the screen put together from them, so moving a window doesn't draw it again. Uses more graphics memory."),
    toggle({
      label: "Copy opaque parts without blending",
      checked: on(OPAQUE_KEY),
      onChange: (v) => void save(OPAQUE_KEY, v),
      hidden: () => !buffered(),
    }),
    errorFor(OPAQUE_KEY),
    toggle({
      label: "Draw a window being resized directly",
      checked: on(DIRECT_RESIZE_KEY),
      onChange: (v) => void save(DIRECT_RESIZE_KEY, v),
      hidden: () => !buffered(),
    }),
    errorFor(DIRECT_RESIZE_KEY),
    label({
      text: "Two ways to make buffered windows cheaper, to compare.",
      color: "$muted",
      size: 13,
      hidden: () => !buffered(),
    }),
    toggle({
      label: "Overlap drawing with the graphics chip",
      checked: () => gpuOverlapOn(setting(GPU_OVERLAP_KEY)),
      onChange: (v) => void save(GPU_OVERLAP_KEY, v),
    }),
    errorFor(GPU_OVERLAP_KEY),
    muted("Starts the next frame while the graphics chip is still drawing this one, so windows resize more smoothly. Turn it off if you see flicker or half-drawn frames. It pauses while someone watches your shared screen."),
    toggle({
      label: "Show the background on a display layer of its own",
      checked: () => backgroundPlaneOn(setting(BACKGROUND_PLANE_KEY)),
      onChange: (v) => void save(BACKGROUND_PLANE_KEY, v),
    }),
    errorFor(BACKGROUND_PLANE_KEY),
    muted("The display shows the background under the windows, so the graphics chip doesn't draw it every frame. Window edges and shadows may look a little darker. Screen sharing still draws it the usual way."),
  );
}

/**
 * Screen sharing: on or off, who is watching, and while it's on, the command to
 * watch from another computer, to this computer's `address` (none while it has
 * no network). The compositor keeps it (it's off whenever the device starts) and
 * asks the user, in its own prompt, before anyone who connects sees anything.
 */
function screenSharing(address: () => string | null): UiNode {
  const [status, setStatus] = signal<ShareStatus | null>(null);
  const [message, setMessage] = signal("");
  onCleanup(stream<ShareStatus>("compositor", "share_watch", null, setStatus, (e) => e && setMessage(errorText(e))));
  const on = () => status()?.state === "on";
  const turn = async (want: boolean) => {
    setMessage("");
    try {
      setStatus(await request<ShareStatus>("compositor", want ? "share_start" : "share_stop", null));
      setMessage("");
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const summary = () => {
    const s = status();
    if (!s) return "";
    if (s.state === "unavailable") return "This device can't share its screen: it needs a Raspberry Pi 4's video hardware.";
    if (s.state === "off") return s.error ? `Sharing stopped: ${s.error}` : "Off. Nothing is sent until you turn it on.";
    const v = s.viewer;
    if (v?.allowed) return `Watched from ${v.address}.`;
    if (v) return `Asking whether ${v.address} may watch…`;
    return `On. Viewers connect to port ${s.port}; you're asked about each one before it sees anything.`;
  };
  const command = () => {
    const s = status();
    const a = address();
    return s && a ? ffplayCommand(a, s.port) : "";
  };
  return vstack(
    { gap: 10, padding: [12, 0, 0, 0] },
    label({ text: "Screen sharing", weight: "bold", size: 14, hidden: () => status()?.state === "unavailable" }),
    toggle({
      label: "Share screen",
      checked: on,
      onChange: (want) => void turn(want),
      hidden: () => status()?.state === "unavailable",
    }),
    muted(summary),
    muted(() => (on() ? "Stop sharing here or with the Sharing button in the top bar." : "")),
    vstack(
      { gap: 6, hidden: () => !on() || command() === "" },
      muted("To watch from another computer, run this there (ffplay comes with FFmpeg):"),
      hstack(
        { gap: 8, align: "center" },
        label({ text: command, size: 12, grow: 1, debug: "ffplayCommand" }),
        button({
          label: "Copy",
          onClick: () => void setClipboard(command()).then(() => setMessage(""), (e: unknown) => setMessage(errorText(e))),
        }),
      ),
    ),
    label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" }),
  );
}

/** A row of the Sound section's lists of outputs and microphones, in logical pixels. */
const DEVICE_ROW = 32;
/** How long the volume slider rests, or an output takes to switch to, before the chime. */
const CHIME_AFTER_MS = 250;
/** How long to wait for audiod to switch to a chosen output before chiming anyway. */
const SWITCH_WAIT_MS = 2000;
/** How long audiod gets to follow a microphone just chosen. */
const INPUT_WAIT_MS = 300;

/** Outputs or microphones as a list, each with an icon for what it is. */
function deviceList(choices: () => SoundChoice[], chosen: () => string | null, choose: (id: string | null) => void): UiNode {
  return virtualList(
    {
      count: () => choices().length,
      rowHeight: DEVICE_ROW,
      h: () => choices().length * DEVICE_ROW + 2,
      w: 420,
      selectable: "single",
      selected: () => {
        const i = choices().findIndex((c) => c.id === chosen());
        return i >= 0 ? [i] : [];
      },
      onSelectionChange: (rows) => {
        const c = choices()[rows[0]];
        if (c && c.id !== chosen()) choose(c.id);
      },
    },
    (i) => {
      const c = () => choices()[i];
      return hstack(
        { gap: 10, align: "center", padding: [0, 10], hidden: () => c() === undefined },
        icon({ name: () => c()?.icon ?? "speaker", color: "$muted" }),
        label({ text: () => c()?.label ?? "", grow: 1, truncate: true }),
      );
    },
  );
}

/** Where sound goes, what listens, and how loud songs play: settings audiod follows. */
function soundSection(shown: () => boolean): UiNode {
  const [outputs, setOutputs] = signal<OutputDevice[]>([]);
  const [inputs, setInputs] = signal<Microphone[]>([]);
  const [listensWith, setListensWith] = signal<string | null>(null);
  const [playingTo, setPlayingTo] = signal<string | null>(null);
  const [volume, setVolume] = signal<number | null>(null);
  // The slider's value while it's dragged, until audiod reports it.
  const [dragged, setDragged] = signal<number | null>(null);
  const [message, setMessage] = signal("");
  // A drag changes faster than audiod answers: one request at a time, ending on the last value.
  const sendVolume = latestOnly((v: number) =>
    request(AUDIO_SERVICE, "volume", { volume: v }).catch((e: unknown) => setMessage(errorText(e))),
  );
  const unreachable = (e: unknown) => setMessage(`Can't reach the sound service: ${errorText(e)}`);
  const loadInputs = () =>
    request<InputsResult>(AUDIO_SERVICE, "inputs", null).then((r) => {
      setInputs(r.inputs);
      setListensWith(r.current ?? null);
    }, unreachable);
  const load = () => {
    void loadInputs();
    return request<OutputsResult>(AUDIO_SERVICE, "outputs", null).then((r) => setOutputs(r.outputs), unreachable);
  };
  whenShown(shown, load);
  // What audiod plays to now, as it changes (after a choice, or a device going away).
  // A short chime, so a new output or volume is heard as it's chosen: the
  // volume's once its slider rests, an output's once audiod plays to it.
  const chime = () => void request(AUDIO_SERVICE, "chime", null).catch(() => {});
  let chimeTimer: number | null = null;
  const chimeSoon = (ms = CHIME_AFTER_MS) => {
    if (chimeTimer !== null) clearTimeout(chimeTimer);
    chimeTimer = setTimeout(() => {
      chimeTimer = null;
      chime();
    }, ms);
  };
  // Chosen, but audiod hasn't switched yet: chimes when it has (or after a
  // while regardless, should the choice not change where sound goes).
  let switching = false;
  const chimeWhenSwitched = () => {
    switching = true;
    chimeSoon(SWITCH_WAIT_MS);
  };
  const stop = stream<AudioStatus>(
    AUDIO_SERVICE,
    "watch",
    {},
    (s) => {
      if (switching && (s.output ?? null) !== untrack(playingTo)) {
        switching = false;
        chimeSoon();
      }
      setPlayingTo(s.output ?? null);
      setVolume(s.volume);
      const d = dragged();
      if (d !== null && Math.abs(d - s.volume) < 0.001) setDragged(null);
    },
    () => {},
  );
  onCleanup(stop);
  const settings = live({
    type: "Setting",
    where: { key: { $in: [AUDIO_OUTPUT_KEY, AUDIO_INPUT_KEY, AUDIO_LEVELING_KEY, AUDIO_AUTO_SWITCH_KEY, AUDIO_ALARMS_AT_ZERO_KEY] } },
  });
  const setting = (key: string) => settings().find((d) => d.data.key === key);
  const chosen = () => chosenDevice(setting(AUDIO_OUTPUT_KEY)?.data.value);
  const choices = () => outputChoices(outputs(), chosen());
  const chosenInput = () => chosenDevice(setting(AUDIO_INPUT_KEY)?.data.value);
  const { save, errorFor } = settingSaver(setting);
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Sound"),
    // The sound service's own errors (the volume, finding outputs), at the top where they're seen.
    label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" }),
    hstack(
      { gap: 10, align: "center" },
      label({ text: "Output", weight: "bold", size: 14, grow: 1 }),
      button({ label: "Look again", onClick: () => void load() }),
    ),
    deviceList(choices, chosen, (id) => {
      chimeWhenSwitched();
      void save(AUDIO_OUTPUT_KEY, id);
    }),
    errorFor(AUDIO_OUTPUT_KEY),
    muted(() => (playingTo() ? `Playing to ${playingTo()}.` : "No sound output: music plays silently.")),
    muted("Automatic plays to the system's default. A USB device plugged in later shows after Look again."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      toggle({
        label: "Switch to headphones when they connect",
        // On unless switched off.
        checked: () => setting(AUDIO_AUTO_SWITCH_KEY)?.data.value !== false,
        onChange: (on) => void save(AUDIO_AUTO_SWITCH_KEY, on),
      }),
    ),
    errorFor(AUDIO_AUTO_SWITCH_KEY),
    muted("Bluetooth headphones play as they connect, and music pauses as they leave. The output above stays as it is, and is where sound goes back to."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      toggle({
        label: "Play alarms when the volume is zero",
        // Off unless switched on.
        checked: () => setting(AUDIO_ALARMS_AT_ZERO_KEY)?.data.value === true,
        onChange: (on) => void save(AUDIO_ALARMS_AT_ZERO_KEY, on),
      }),
    ),
    errorFor(AUDIO_ALARMS_AT_ZERO_KEY),
    muted("Alarms are heard over music, which quiets while they play. With this on, they're heard at half volume even with the volume all the way down."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0], hidden: () => volume() === null },
      label({ text: "Volume", w: 90 }),
      slider({
        min: 0,
        max: 1,
        step: 0.01,
        w: 220,
        value: () => dragged() ?? volume() ?? 0,
        onChange: (v) => {
          setDragged(v);
          sendVolume(v);
          chimeSoon();
        },
      }),
      muted(() => `${Math.round((dragged() ?? volume() ?? 0) * 100)}%`),
    ),
    muted("How loud everything Moxon plays is, as the volume keys and Music set it. Choosing an output or a volume plays a short chime, so you hear it."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Levelling", w: 90 }),
      select({
        options: LEVELINGS.map(([, name]) => name),
        value: () => levelingLabel(levelingOf(setting(AUDIO_LEVELING_KEY)?.data.value)),
        onChange: (v) => {
          const l = levelingFrom(v);
          if (l) void save(AUDIO_LEVELING_KEY, l);
        },
      }),
    ),
    errorFor(AUDIO_LEVELING_KEY),
    muted("Plays songs at an even loudness, from the ReplayGain their files are tagged with. Each album alike keeps an album's quiet and loud songs as the album has them. Songs without it play as they are."),
    hstack({ padding: [8, 0, 0, 0] }, label({ text: "Microphone", weight: "bold", size: 14 })),
    // audiod follows the setting in its own time: ask again a moment after choosing.
    deviceList(
      () => inputChoices(inputs(), chosenInput()),
      chosenInput,
      (id) => void save(AUDIO_INPUT_KEY, id).then(() => setTimeout(() => void loadInputs(), INPUT_WAIT_MS)),
    ),
    errorFor(AUDIO_INPUT_KEY),
    muted(() => inputNote(inputs(), listensWith())),
    muted("The top bar shows a microphone, and which app is listening, whenever it's on. Permissions has the apps that may."),
  );
}

/** The settings the compositor follows for the mouse and keyboard: the scroll
 * wheel turned around, how far it scrolls (a multiple of its usual step), how a
 * mouse moves the pointer (on a device; macOS moves the hosted window's),
 * tapping a touchpad to click,
 * Caps Lock as another Control key, and how a held key repeats. */
const REVERSE_SCROLL_KEY = "input.reverse_scroll";
const SCROLL_SPEED_KEY = "input.scroll_speed";
const POINTER_SPEED_KEY = "input.pointer_speed";
const POINTER_ACCELERATION_KEY = "input.pointer_acceleration";
const CAPS_LOCK_CTRL_KEY = "input.caps_lock_is_control";
const REPEAT_DELAY_KEY = "input.key_repeat_delay";
const REPEAT_RATE_KEY = "input.key_repeat_rate";

function mouseSection(shown: () => boolean): UiNode {
  const settings = live({ type: "Setting", where: { key: { $in: [POINTER_SPEED_KEY, POINTER_ACCELERATION_KEY, TAP_TO_CLICK_KEY, REVERSE_SCROLL_KEY, SCROLL_SPEED_KEY] } } });
  const setting = (key: string) => settings().find((d) => d.data.key === key);
  const { save, errorFor } = settingSaver(setting);
  // The slider's value while it's dragged, so it doesn't jump back while saves catch up.
  const [dragged, setDragged] = signal<number | null>(null);
  const saveSpeed = latestOnly((v: number) => save(SCROLL_SPEED_KEY, v));
  const speed = () => dragged() ?? scrollSpeed(setting(SCROLL_SPEED_KEY)?.data.value);
  const [draggedPointer, setDraggedPointer] = signal<number | null>(null);
  const savePointer = latestOnly((v: number) => save(POINTER_SPEED_KEY, v));
  const pointer = () => draggedPointer() ?? pointerSpeed(setting(POINTER_SPEED_KEY)?.data.value);
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Mouse"),
    hstack(
      { gap: 10, align: "center" },
      label({ text: "Pointer speed", w: 120 }),
      muted("Slow"),
      slider({
        min: POINTER_SPEED_MIN,
        max: POINTER_SPEED_MAX,
        step: 0.1,
        w: 200,
        value: pointer,
        onChange: (v) => {
          setDraggedPointer(v);
          savePointer(v);
        },
      }),
      muted("Fast"),
      muted(() => pointerSpeedLabel(pointer())),
    ),
    errorFor(POINTER_SPEED_KEY),
    muted("How far moving the mouse moves the pointer."),
    toggle({
      label: "Pointer acceleration",
      checked: () => pointerAccelerates(setting(POINTER_ACCELERATION_KEY)?.data.value),
      onChange: (on) => void save(POINTER_ACCELERATION_KEY, pointerAcceleration(on)),
    }),
    errorFor(POINTER_ACCELERATION_KEY),
    muted("Moving the mouse faster moves the pointer further. With this off, the pointer goes as far as the mouse does, however fast it's moved."),
    toggle({
      label: "Tap to click",
      checked: () => tapClicks(setting(TAP_TO_CLICK_KEY)?.data.value),
      onChange: (on) => void save(TAP_TO_CLICK_KEY, on),
    }),
    errorFor(TAP_TO_CLICK_KEY),
    muted("Tapping a touchpad clicks, and tapping it with two fingers is a right click. With this off, press the touchpad down instead."),
    toggle({
      label: "Reverse scrolling direction",
      checked: () => setting(REVERSE_SCROLL_KEY)?.data.value === true,
      onChange: (on) => void save(REVERSE_SCROLL_KEY, on),
    }),
    errorFor(REVERSE_SCROLL_KEY),
    muted("Rolling the wheel down moves what's shown down, as dragging it would, rather than moving down the page."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Scrolling speed", w: 120 }),
      muted("Slow"),
      slider({
        min: SCROLL_SPEED_MIN,
        max: SCROLL_SPEED_MAX,
        step: 0.25,
        w: 200,
        value: speed,
        onChange: (v) => {
          setDragged(v);
          saveSpeed(v);
        },
      }),
      muted("Fast"),
      muted(() => speedLabel(speed())),
    ),
    errorFor(SCROLL_SPEED_KEY),
    muted("How far each turn of the scroll wheel moves what's shown."),
    computersPart(),
  );
}

/** The keyboard: Caps Lock, key repeat, which keys do what, and the modifiers for
 * dragging and clicking. `window` is the window's id. */
function keyboardSection(shown: () => boolean, window: () => number): UiNode {
  const settings = live({ type: "Setting", where: { key: { $in: [CAPS_LOCK_CTRL_KEY, REPEAT_DELAY_KEY, REPEAT_RATE_KEY] } } });
  const setting = (key: string) => settings().find((d) => d.data.key === key);
  const { save, errorFor } = settingSaver(setting);
  const [draggedDelay, setDraggedDelay] = signal<number | null>(null);
  const saveDelay = latestOnly((v: number) => save(REPEAT_DELAY_KEY, v));
  const delay = () => draggedDelay() ?? repeatDelay(setting(REPEAT_DELAY_KEY)?.data.value);
  const [draggedRate, setDraggedRate] = signal<number | null>(null);
  const saveRate = latestOnly((v: number) => save(REPEAT_RATE_KEY, v));
  const rate = () => draggedRate() ?? repeatRate(setting(REPEAT_RATE_KEY)?.data.value);
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Keyboard"),
    toggle({
      label: "Use Caps Lock as Control",
      checked: () => setting(CAPS_LOCK_CTRL_KEY)?.data.value === true,
      onChange: (on) => void save(CAPS_LOCK_CTRL_KEY, on),
    }),
    errorFor(CAPS_LOCK_CTRL_KEY),
    muted("Caps Lock becomes another Control key, for shortcuts such as Ctrl+C, and no longer turns capitals on."),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Delay until repeat", w: 120 }),
      muted("Short"),
      slider({
        min: REPEAT_DELAY_MIN,
        max: REPEAT_DELAY_MAX,
        step: 50,
        w: 200,
        value: delay,
        onChange: (v) => {
          setDraggedDelay(v);
          saveDelay(v);
        },
      }),
      muted("Long"),
      muted(() => delayLabel(delay())),
    ),
    errorFor(REPEAT_DELAY_KEY),
    hstack(
      { gap: 10, align: "center" },
      label({ text: "Key repeat rate", w: 120 }),
      muted("Slow"),
      slider({
        min: REPEAT_RATE_MIN,
        max: REPEAT_RATE_MAX,
        step: 1,
        w: 200,
        value: rate,
        onChange: (v) => {
          setDraggedRate(v);
          saveRate(v);
        },
      }),
      muted("Fast"),
      muted(() => rateLabel(rate())),
    ),
    errorFor(REPEAT_RATE_KEY),
    muted("Holding a key types it again and again: after this long, this many times a second."),
    vstack({ padding: [8, 0, 0, 0] }, keymapPart(shown, window)),
  );
}

/** A list of time zones (or their cities) to pick from: each row's city,
 * country and offsets. Each time it's shown, it scrolls to the one chosen. */
function zoneList(
  shown: () => boolean,
  rows: () => ReturnType<typeof searchZones>,
  chosen: () => string | undefined,
  onPick: (zone: string) => void,
): UiNode {
  const control = listControl();
  // Only as it's shown (not as one is picked or typed for), and once the setting has loaded.
  let scrolled = false;
  effect(() => {
    if (!shown()) {
      scrolled = false;
      return;
    }
    if (scrolled || chosen() === undefined) return;
    scrolled = true;
    untrack(() => {
      const i = rows().findIndex((z) => z[0] === chosen());
      if (i >= 0) control.scrollTo(Math.max(0, i - 2));
    });
  });
  return virtualList(
    {
      control,
      count: () => rows().length,
      rowHeight: 28,
      h: 224,
      hidden: () => rows().length === 0,
      selectable: "single",
      selected: () => {
        const i = rows().findIndex((z) => z[0] === chosen());
        return i < 0 ? [] : [i];
      },
      onSelectionChange: (picked) => {
        const z = untrack(rows)[picked[0]];
        if (z && z[0] !== untrack(chosen)) onPick(z[0]);
      },
    },
    (i) =>
      hstack(
        { gap: 10, align: "center", padding: [0, 10] },
        label({ text: () => cityOf(rows()[i]?.[0] ?? ""), w: 170, truncate: true }),
        label({ text: () => rows()[i]?.[1] ?? "", color: "$muted", size: 13, grow: 1, truncate: true }),
        label({ text: () => (rows()[i] ? offsetsLine(rows()[i]) : ""), color: "$muted", size: 13 }),
      ),
  );
}

/** The field that searches the time zones, to focus from code. */
const zoneSearch = textControl();

/** The time zone the clock and apps show. */
function dateTimeSection(shown: () => boolean): UiNode {
  const settings = live({ type: "Setting", where: { key: TIME_ZONE_KEY } });
  const zone = () => {
    const v = settings().find((d) => d.data.key === TIME_ZONE_KEY)?.data.value;
    return typeof v === "string" && v !== "" ? v : undefined;
  };
  const { save, errorFor } = settingSaver((key) => settings().find((d) => d.data.key === key));
  const [query, setQuery] = signal("");
  const found = () => searchZones(query());
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Date & Time"),
    hstack({ gap: 10, align: "center" }, label({ text: "Time zone", w: 120 }), label({ text: () => zoneLine(zone()), grow: 1, truncate: true })),
    errorFor(TIME_ZONE_KEY),
    textField({ search: true, control: zoneSearch, placeholder: "Search by city, region or country", value: query, onChange: setQuery, w: 360 }),
    zoneList(shown, found, zone, (z) => void save(TIME_ZONE_KEY, z)),
    note(() => (found().length === 0 ? `No time zone matches “${query()}”.` : "")),
    hstack(
      { gap: 10, align: "center" },
      button({ label: "Use the device's time zone", hidden: () => zone() === undefined, onClick: () => void save(TIME_ZONE_KEY, null) }),
    ),
    muted("The clock in the menu bar changes at once. Apps use the new time zone the next time they start."),
  );
}

/** The language apps format dates and numbers, and sort text, in. */
function languageSection(shown: () => boolean): UiNode {
  const settings = live({ type: "Setting", where: { key: { $in: [LANGUAGE_KEY, TIME_ZONE_KEY] } } });
  const setting = (key: string) => settings().find((d) => d.data.key === key);
  const { save, errorFor } = settingSaver(setting);
  const language = () => languageFrom(setting(LANGUAGE_KEY)?.data.value);
  const zone = () => {
    const v = setting(TIME_ZONE_KEY)?.data.value;
    return typeof v === "string" && v !== "" ? v : undefined;
  };
  // The time the samples show: now, as the section is shown.
  const [now, setNow] = signal(new Date());
  whenShown(shown, () => setNow(new Date()));
  const sample = () => {
    try {
      return samples(language(), now(), zone());
    } catch {
      return { date: "", number: "" };
    }
  };
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Language"),
    hstack(
      { gap: 10, align: "center" },
      label({ text: "Language", w: 120 }),
      select({
        options: () => languageOptions(language()),
        value: () => languageLabel(language()),
        onChange: (v) => {
          const tag = languageOf(v);
          if (tag) void save(LANGUAGE_KEY, tag);
        },
      }),
    ),
    errorFor(LANGUAGE_KEY),
    hstack({ gap: 10, align: "center" }, label({ text: "Dates", w: 120 }), label({ text: () => sample().date, grow: 1, truncate: true })),
    hstack({ gap: 10, align: "center" }, label({ text: "Numbers", w: 120 }), label({ text: () => sample().number, grow: 1, truncate: true })),
    muted("Apps format dates and numbers, and sort lists, this way the next time they start. Their menus and buttons stay in English."),
  );
}

/** What the web browsers leave out of pages. */
function webSection(shown: () => boolean): UiNode {
  const settings = live({ type: "Setting", where: { key: BLOCK_ADS_KEY } });
  const setting = () => settings()[0];
  const { save, errorFor } = settingSaver(setting);
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Web"),
    toggle({
      label: "Block adverts and trackers",
      checked: () => blocksAds(setting()?.data.value),
      onChange: (on) => void save(BLOCK_ADS_KEY, on),
    }),
    errorFor(BLOCK_ADS_KEY),
    muted("Pages load faster and take less memory. If one doesn't work, turn this off and load the page again. It's for Web and Web Lite."),
  );
}

/** Where the device is, for the weather, and the weather there now. */
function locationSection(shown: () => boolean): UiNode {
  const settings = live({ type: "Setting", where: { key: { $in: [LOCATION_KEY, TIME_ZONE_KEY, FAHRENHEIT_KEY] } } });
  const setting = (key: string) => settings().find((d) => d.data.key === key);
  const { save, errorFor } = settingSaver(setting);
  const place = () => placeFrom(setting(LOCATION_KEY)?.data.value);
  const zone = () => setting(TIME_ZONE_KEY)?.data.value;
  const fahrenheit = () => fahrenheitFor(setting(FAHRENHEIT_KEY)?.data.value, place());
  const [query, setQuery] = signal("");
  const found = () => searchZones(query());
  // What weatherd found for the query, and how the search went.
  const [online, setOnline] = signal<FoundPlace[]>([]);
  const [searchNote, setSearchNote] = signal("");
  const [name, setName] = signal("");
  const [lat, setLat] = signal("");
  const [lon, setLon] = signal("");
  const [typedError, setTypedError] = signal("");
  // The weather at the place, or why it isn't known.
  const [weather, setWeather] = signal<Weather | null>(null);
  const [weatherNote, setWeatherNote] = signal("");
  const choose = (p: Place) => void save(LOCATION_KEY, p);
  const saveTyped = () => {
    const p = typedPlace(name(), lat(), lon());
    if (typeof p === "string") return setTypedError(p);
    setTypedError("");
    choose(p);
  };
  const searchOnline = async () => {
    const q = untrack(query).trim();
    if (q === "") return;
    setSearchNote("Searching…");
    try {
      const r = await request<PlaceSearchResult>(WEATHER_SERVICE, "search", { name: q });
      if (untrack(query).trim() !== q) return;
      setOnline(r.places);
      setSearchNote(r.places.length === 0 ? `Nothing called “${q}” was found.` : "");
    } catch (e) {
      setOnline([]);
      setSearchNote(`Couldn't search: ${errorText(e)}`);
    }
  };
  // Fetch the weather each time the section is shown, and when the place changes.
  effect(() => {
    const p = place();
    if (!shown()) return;
    setWeather(null);
    if (!p) return setWeatherNote("");
    setWeatherNote("Finding the weather…");
    const at = { latitude: p.latitude, longitude: p.longitude };
    request<Weather>(WEATHER_SERVICE, "now", at)
      .then((w) => {
        const now = untrack(place);
        if (now?.latitude !== at.latitude || now?.longitude !== at.longitude) return;
        setWeather(w);
        setWeatherNote("");
      })
      .catch((e: unknown) => setWeatherNote(`Couldn't get the weather: ${errorText(e)}`));
  });
  // The chosen city's own time zone, when it isn't the one set.
  const otherZone = () => {
    const z = place()?.zone;
    return z && z !== zone() && zoneNamed(z) ? z : null;
  };
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Location"),
    hstack({ gap: 10, align: "center" }, label({ text: "Location", w: 120 }), label({ text: () => placeLine(place()), grow: 1, truncate: true })),
    errorFor(LOCATION_KEY),
    hstack(
      { gap: 10, align: "center", hidden: () => weather() === null },
      label({ text: "Weather", w: 120 }),
      icon({ name: () => weatherIcon(weather()?.code ?? 3, weather()?.isDay ?? true), color: "$muted" }),
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => { const w = weather(); return w ? weatherLine(w, fahrenheit()) : ""; } }),
        muted(() => { const w = weather(); return w ? detailsLine(w, fahrenheit()) : ""; }),
      ),
    ),
    note(weatherNote),
    hstack(
      { gap: 10, align: "center" },
      button({
        label: () => `Use ${cityOf(otherZone() ?? "")}'s time zone too`,
        hidden: () => otherZone() === null,
        onClick: () => void save(TIME_ZONE_KEY, otherZone()),
      }),
      button({ label: "Clear location", hidden: () => place() === null, onClick: () => void save(LOCATION_KEY, null) }),
    ),
    errorFor(TIME_ZONE_KEY),
    toggle({
      label: "Show temperatures in Fahrenheit",
      checked: fahrenheit,
      onChange: (on) => void save(FAHRENHEIT_KEY, on),
    }),
    errorFor(FAHRENHEIT_KEY),
    subheading("Find a place"),
    hstack(
      { gap: 10, align: "center" },
      textField({
        search: true,
        placeholder: "A city, town or postal code",
        value: query,
        onChange: (q) => {
          setQuery(q);
          setOnline([]);
          setSearchNote("");
        },
        onSubmit: () => void searchOnline(),
        w: 300,
      }),
      button({ label: "Search online", icon: "search", onClick: () => void searchOnline() }),
    ),
    note(searchNote),
    virtualList(
      {
        count: () => online().length,
        rowHeight: 28,
        h: () => Math.min(online().length, 6) * 28,
        hidden: () => online().length === 0,
        selectable: "single",
        selected: () => [],
        onSelectionChange: (rows) => {
          const f = untrack(online)[rows[0]];
          if (f) choose(placeFound(f));
        },
      },
      (i) =>
        hstack(
          { gap: 10, align: "center", padding: [0, 10] },
          label({ text: () => online()[i]?.name ?? "", w: 170, truncate: true }),
          label({
            text: () => [online()[i]?.region, online()[i]?.country].filter(Boolean).join(", "),
            color: "$muted",
            size: 13,
            grow: 1,
            truncate: true,
          }),
        ),
    ),
    muted("Search online for any place, or pick one of these cities, which works offline."),
    zoneList(shown, found, () => place()?.zone, (z) => {
      const row = zoneNamed(z);
      if (row) choose(placeOf(row));
    }),
    note(() => (found().length === 0 ? `No city in the list matches “${query()}”.` : "")),
    subheading("Or enter a place by hand"),
    hstack(
      { gap: 10, align: "center" },
      textField({ placeholder: "Name", value: name, onChange: setName, w: 160 }),
      textField({ placeholder: "Latitude", value: lat, onChange: setLat, w: 130, onSubmit: saveTyped }),
      textField({ placeholder: "Longitude", value: lon, onChange: setLon, w: 130, onSubmit: saveTyped }),
      button({ label: "Save", onClick: saveTyped }),
    ),
    label({ text: typedError, color: "$danger", size: 13, hidden: () => typedError() === "" }),
    muted("Latitude and longitude in degrees, such as 47.61 and -122.33, or 47.61 N and 122.33 W."),
    muted("The location is kept on this device. The weather comes from Open-Meteo (open-meteo.com), which is sent the place's name when you search and its latitude and longitude, to about a kilometre, for the weather."),
  );
}

/** The picture cache's line in Storage. */
function cacheText(c: CacheUsageResult | null): string {
  if (!c) return "Pictures from the web: …";
  if (c.blobs === 0) return "Pictures from the web: none kept";
  return `Pictures from the web: ${bytes(c.bytes)} (${countText(c.blobs, "picture", "pictures")})`;
}

/** Database, the app that browses the database. */
const DATABASE_APP = "org.moxon-os.browser";

// --- Mail ------------------------------------------------------------------------

/** How far back maild keeps mail: what the account's `backfill` says, changed
 * with maild's `backfill` call (which the account's document then shows). */
function mailSection(shown: () => boolean): UiNode {
  const accounts = live({ type: "MailAccount", limit: 1 });
  const account = () => accounts()[0];
  const keep = () => keepFrom(account()?.data.backfill);
  const [message, setMessage] = signal("");
  const picker = datePicker({ title: "Keep mail since" });
  const backfill = async (params: BackfillParams) => {
    try {
      await request(MAIL_SERVICE, "backfill", params);
      setMessage("");
    } catch (e) {
      setMessage(`Couldn't change this: ${errorText(e)}`);
    }
  };
  const choose = (choice: string) => {
    const p = choiceParams(choice);
    if (p === null) return;
    if (p !== "date") return void backfill(p);
    const k = untrack(keep);
    picker.open(k.kind === "since" ? dayIso(k.since) : "", (iso) => {
      const since = dayFromIso(iso);
      if (since !== null) void backfill({ on: true, since });
    });
  };
  const signedIn = () => account() !== undefined && account()!.data.signedOut !== true;
  // Signing in on this device: maild opens Google's page in Web and answers
  // once the user has signed in there (or gives up after 10 minutes). Pressed
  // again meanwhile, it starts over, and the older call's answer is ignored.
  const [waiting, setWaiting] = signal(false);
  let attempt = 0;
  const signIn = async () => {
    const mine = ++attempt;
    setWaiting(true);
    setMessage("");
    try {
      await request(MAIL_SERVICE, "login", {}, { timeoutMs: (MAIL_LOGIN_TIMEOUT_SECS + 30) * 1000 });
    } catch (e) {
      if (mine === attempt) {
        const code = typeof (e as { code?: unknown }).code === "string" ? (e as { code: string }).code : "";
        setMessage(signInProblem(code, errorText(e)));
      }
    } finally {
      if (mine === attempt) setWaiting(false);
    }
  };
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Mail"),
    label({ text: () => (typeof account()?.data.address === "string" ? (account()!.data.address as string) : "No mail account is signed in.") }),
    note(() => storedLine(account()?.data)),
    hstack(
      { gap: 8, align: "center" },
      button({ label: () => signInLabel(waiting(), signedIn()), onClick: () => void signIn() }),
    ),
    vstack({ hidden: () => !waiting() }, muted("Sign in with Google in the Web window. This waits up to 10 minutes.")),
    vstack(
      { gap: 6, hidden: () => !signedIn() },
      hstack(
        { gap: 8, align: "center" },
        label({ text: "Keep mail since" }),
        select({ options: () => keepOptions(keep()), value: () => keepLabel(keep()), onChange: choose }),
      ),
      muted("Older mail is fetched back to this day, and mail from before it is removed from this device, a batch every few minutes. Gmail keeps all of it."),
    ),
    note(message),
    subheading("In the Mail app"),
    mailOptions(),
    picker.node,
  );
}

// --- Storage ---------------------------------------------------------------------

/** The Storage section's table of document types. */
const USAGE_COLUMNS: Column[] = [
  { key: "type", title: "Type", width: 140, grow: 1, sortable: true },
  { key: "docs", title: "Documents", width: 90, align: "right", sortable: true },
  { key: "data", title: "Data", width: 80, align: "right", sortable: true },
  { key: "files", title: "Files", width: 80, align: "right", sortable: true },
  { key: "total", title: "Total", width: 80, align: "right", sortable: true },
];

function storageSection(shown: () => boolean): UiNode {
  const [stats, setStats] = signal<StatsResult | null>(null);
  // Counting every type's bytes reads all the documents: seconds on a big database,
  // so it comes after the totals, which are quick.
  const [usage, setUsage] = signal<UsageResult | null>(null);
  const [usageSort, setUsageSort] = signal<Sort | undefined>({ key: "total", dir: "desc" });
  const rows = () => {
    const u = usage();
    return u ? usageRows(u, stats()?.blob_bytes ?? 0, usageSort()) : [];
  };
  const [cache, setCache] = signal<CacheUsageResult | null>(null);
  const [message, setMessage] = signal("");
  const [cacheMessage, setCacheMessage] = signal("");
  const refresh = async () => {
    try {
      setStats(await request<StatsResult>("db", "stats", null));
      setCache(await request<CacheUsageResult>("db", "cache_usage", null));
      setUsage(await request<UsageResult>("db", "usage", {}, { timeoutMs: 120_000 }));
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const s = () => stats();
  whenShown(shown, refresh);
  const [browseMessage, setBrowseMessage] = signal("");
  // Database, the database browser. session starts it if it isn't running, and
  // has its window brought forward if it is (it never restarts an app for an app).
  const openDatabase = async () => {
    try {
      await request("session", "launch", { app: DATABASE_APP });
      setBrowseMessage("");
    } catch (e) {
      setBrowseMessage(`Couldn't open Database: ${errorText(e)}`);
    }
  };
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Storage"),
    label({ text: () => (s() ? `Database: ${bytes(s()!.db_bytes)}, ${count(s()!.docs)} documents of ${count(s()!.types)} types` : "…") }),
    muted(() => (s() ? `${count(s()!.blobs)} blobs (${bytes(s()!.blob_bytes)}), ${count(s()!.change_sets)} changes in history` : "")),
    subheading("By type"),
    muted("What each type of document takes: its data, and the files (pictures, music, attachments) it uses. The database file also holds history and indexes, so it is bigger than the data alone."),
    label({ text: "Counting…", color: "$muted", hidden: () => usage() !== null }),
    table(
      {
        count: () => rows().length,
        rowHeight: 24,
        // Its rows and header, up to ten rows; it scrolls past that.
        h: () => 26 + 24 * Math.min(10, Math.max(1, rows().length)),
        striped: true,
        hidden: () => usage() === null,
        columns: USAGE_COLUMNS,
        sort: usageSort,
        onSort: (key) => setUsageSort(nextSort(untrack(usageSort), key)),
      },
      (n) => {
        const r = () => rows()[n];
        const cell = (text: () => string) =>
          label({ text, size: 13, color: "$muted", align: "right", truncate: true });
        return hstack(
          { align: "center" },
          label({ text: () => (r() ? (r()!.type ?? "Files no document uses now") : ""), size: 13, truncate: true }),
          cell(() => (r()?.type ? count(r()!.docs) : "")),
          cell(() => (r()?.type ? bytes(r()!.data) : "")),
          cell(() => (r() ? bytes(r()!.files) : "")),
          cell(() => (r() ? bytes(rowTotal(r()!)) : "")),
        );
      },
    ),
    hstack(
      { gap: 10, align: "center" },
      button({ icon: "database", label: "Browse the database", onClick: () => void openDatabase() }),
      muted(browseMessage),
    ),
    hstack(
      { gap: 10, align: "center" },
      label({ text: () => cacheText(cache()), grow: 1 }),
      button({
        label: "Clear",
        hidden: () => (cache()?.blobs ?? 0) === 0,
        onClick: async () => {
          try {
            const freed = await request<CacheUsageResult>("db", "clear_cache", null);
            setCacheMessage(`Cleared ${bytes(freed.bytes)}. Recent posts' pictures are fetched again as feeds refresh.`);
          } catch (e) {
            setCacheMessage(errorText(e));
          }
          void refresh();
        },
      }),
    ),
    muted("Pictures from the web in Feeds, and in emails whose pictures you chose to show, are kept for 30 days."),
    muted(cacheMessage),
    muted(message),
  );
}

// --- Backup ----------------------------------------------------------------------

function backupSection(shown: () => boolean): UiNode {
  const [status, setStatus] = signal<BackupStatus | null>(null);
  const [message, setMessage] = signal("");
  // The backups listed for a drive, once asked for.
  const [listed, setListed] = signal<{ drive: string; backups: BackupInfo[] } | null>(null);
  const [confirm, setConfirm] = signal<{ drive: string; backup: BackupInfo } | null>(null);
  onCleanup(stream<BackupStatus>("backup", "watch", null, setStatus, (e) => e && setMessage(`backupd: ${e.message}`)));

  const hour = 60 * 60 * 1000;
  const act = async (doing: string, f: () => Promise<string>) => {
    setMessage(doing);
    try {
      setMessage(await f());
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const list = (drive: string) =>
    act("Reading the drive…", async () => {
      const r = await request<BackupsResult>("backup", "backups", { drive });
      setListed({ drive, backups: r.backups });
      return r.backups.length ? "" : "No backups on this drive yet.";
    });
  const backUp = (drive: string) =>
    act("Backing up…", async () => {
      const r = await request<BackedUp>("backup", "back_up", { drive }, { timeoutMs: hour });
      return `Backed up: ${r.blobs_copied} new files, ${bytes(r.bytes_copied)} copied.`;
    });
  const restore = (drive: string, b: BackupInfo) =>
    act("Restoring…", async () => {
      const w = await request<WentBack>("backup", "restore", { drive, name: b.name }, { timeoutMs: hour });
      setListed(null);
      const undo = w.changed + w.brought_back + w.deleted > 0 ? " You can undo it under Restore points." : "";
      return `${wentBackLine(w, dateTimeText(w.taken))}${undo}`;
    });
  const progress = () => {
    const b = status()?.busy;
    if (!b) return "";
    const pct = b.total ? Math.floor((100 * b.done) / b.total) : 0;
    return `${b.doing === "backing_up" ? "Backing up to" : "Restoring from"} ${b.drive}: ${pct}%`;
  };
  const offsite = offsitePart(
    () => status()?.offsite ?? null,
    () => status()?.sync ?? null,
  );
  const points = restorePointsPart(shown, () => status()?.went_back ?? null);
  const describeDrive = (d: Drive) => {
    const size = `${bytes(d.bytes)}, ${bytes(d.free)} free`;
    if (!d.set_up) return `${d.id} · ${size} · not used for backups`;
    return `${d.id} · ${size} · ${d.last ? `last backup ${dateTimeText(d.last.taken)}` : "no backup of this device yet"}`;
  };
  return vstack(
    { gap: 10, hidden: () => !shown() },
    heading("Backup"),
    vstack(
      { gap: 6, hidden: () => (status()?.places ?? []).length === 0 },
      subheading("Last good backups"),
      each(
        () => status()?.places ?? [],
        (p) => p.place,
        (p) =>
          vstack(
            { gap: 4 },
            label({ text: () => backupPlaceLine(p(), dateTimeText) }),
            label({ text: () => p().problem ?? "", color: "$danger", size: 13, hidden: () => !p().problem }),
            hstack(
              { hidden: () => p().place !== "drive" || !p().problem },
              button({
                label: "Stop using a USB drive",
                onClick: () => void act("", async () => {
                  await request("backup", "forget_drives", null);
                  return "No more reminders, until you back up to a drive again.";
                }),
              }),
            ),
          ),
        { gap: 8 },
      ),
      muted("Some of each backup is read back to check it. The newest one on the server is restored weekly as a test."),
    ),
    points.part,
    subheading("Backup drives"),
    muted("Your documents and files, copied to a USB drive formatted as exFAT, or to a backup server (below). A backup drive gets a backup when it's plugged in and daily while it stays in. Saved passwords go too, locked with their passphrase; everything else in a drive's backups can be read by anyone who has it. Mail and Wi-Fi passwords aren't included."),
    label({ text: () => (status() ? (status()!.drives.length ? "" : "Plug in a USB drive formatted as exFAT.") : "Asking backupd…"), hidden: () => (status()?.drives.length ?? 0) > 0 }),
    each(
      () => status()?.drives ?? [],
      (d) => d.id,
      (d) =>
        vstack(
          { gap: 6 },
          label({ text: () => describeDrive(d()) }),
          hstack(
            { gap: 8 },
            button({
              label: "Use for backups",
              hidden: () => d().set_up,
              onClick: () => void act("Setting up the drive…", async () => {
                await request("backup", "setup", { drive: d().id });
                return "This drive is now a backup drive.";
              }),
            }),
            button({ label: "Back up now", hidden: () => !d().set_up, onClick: () => void backUp(d().id) }),
            button({ label: "Show backups", hidden: () => !d().set_up, onClick: () => void list(d().id) }),
          ),
        ),
      { gap: 12 },
    ),
    label({ text: progress, color: "$muted", size: 13, hidden: () => !status()?.busy }),
    progressBar({
      value: () => {
        const b = status()?.busy;
        return b ? { done: b.done, total: b.total || null } : null;
      },
      text: false,
      max_w: 360,
      hidden: () => !status()?.busy,
    }),
    label({ text: () => status()?.error ?? "", color: "$danger", hidden: () => !status()?.error }),
    label({ text: message, color: "$muted", size: 13, hidden: () => message() === "" }),
    offsite.part,
    each(
      () => listed()?.backups ?? [],
      (b) => b.name,
      (b) =>
        hstack(
          { gap: 10, align: "center" },
          label({ text: () => dateTimeText(b().taken), w: 200 }),
          muted(() => `${bytes(b().bytes)} · ${b().this_device ? "this device" : `device ${b().device.slice(0, 6)}`}`),
          button({ label: "Restore…", onClick: () => setConfirm({ drive: listed()!.drive, backup: b() }) }),
        ),
      { gap: 4 },
    ),
    dialog(
      { hidden: () => confirm() === null, onCancel: () => setConfirm(null), gap: 10, padding: 16, w: 440 },
      label({ text: "Restore this backup?", size: 16, weight: "bold" }),
      muted(() => {
        const c = confirm();
        if (!c) return "";
        const from = `the backup from ${dateTimeText(c.backup.taken)}`;
        return c.backup.this_device
          ? `Documents you've changed or deleted go back to how they were in ${from}. Anything you've made since stays, and mail isn't touched. You can undo this.`
          : `It's of another device. Every document here, other than mail, is replaced with ${from}. This device keeps its own settings for the screen, pointer, sleep and sound output. You can undo this. Its saved passwords come too, unless this device has some already.`;
      }),
      hstack(
        { gap: 8 },
        button({ label: "Cancel", onClick: () => setConfirm(null) }),
        button({
          label: "Restore",
          onClick: () => {
            const c = confirm();
            setConfirm(null);
            if (c) void restore(c.drive, c.backup);
          },
        }),
      ),
    ),
    // Last: a dialog is drawn in order, over what comes before it.
    points.dialog,
    offsite.codeDialog,
  );
}

// Restore points: every document but mail as it was, which dbd takes hourly. Going
// back is one undoable change, done through backupd (dbd takes it only from system
// services).
/** The part, and the dialog that asks first, to put at the section's top level. */
function restorePointsPart(shown: () => boolean, wentBack: () => WentBack | null): { part: UiNode; dialog: UiNode } {
  const [list, setList] = signal<RestorePointsResult | null>(null);
  const [all, setAll] = signal(false);
  const [message, setMessage] = signal("");
  const [working, setWorking] = signal(false);
  const [confirm, setConfirm] = signal<RestorePointInfo | null>(null);
  const timeoutMs = 10 * 60_000;
  const refresh = async () => {
    try {
      setList(await request<RestorePointsResult>("db", "restore_points", null));
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const act = async (doing: string, f: () => Promise<string>) => {
    if (working()) return;
    setWorking(true);
    setMessage(doing);
    try {
      setMessage(await f());
    } catch (e) {
      setMessage(errorText(e));
    }
    setWorking(false);
    void refresh();
  };
  const takeNow = () =>
    act("Taking a restore point…", async () => {
      const r = await request<TakeRestorePointResult>("db", "take_restore_point", null, { timeoutMs });
      return r.taken ? "" : "Nothing has changed since the newest one.";
    });
  const goBack = (p: RestorePointInfo) =>
    act("Going back…", async () => {
      const w = await request<WentBack>("backup", "go_back", { taken: p.taken }, { timeoutMs });
      // The status says what it did, beside Undo, unless it did nothing.
      return w.changed + w.brought_back + w.deleted > 0 ? "" : wentBackLine(w, dateTimeText(w.taken));
    });
  const undo = () =>
    act("Undoing…", async () => {
      await request("backup", "undo_go_back", null, { timeoutMs });
      return "Undone. Everything is as it was before you went back.";
    });
  const rows = () => {
    const points = list()?.points ?? [];
    return all() ? points : points.slice(0, FIRST_POINTS);
  };
  whenShown(shown, refresh);
  const part = vstack(
    { gap: 8 },
    subheading("Restore points"),
    muted("Your documents as they were, kept on this device. One is taken every hour when something has changed. Mail isn't included. They're lost if the device is, so keep a backup too."),
    label({ text: "None yet.", color: "$muted", size: 13, hidden: () => list()?.points.length !== 0 }),
    each(
      rows,
      (p) => String(p.taken),
      (p) =>
        hstack(
          { gap: 10, align: "center" },
          label({ text: () => dateTimeText(p().taken), w: 200 }),
          muted(() => countText(p().docs, "document", "documents")),
          button({ label: "Go back…", onClick: () => setConfirm(p()) }),
        ),
      { gap: 4 },
    ),
    hstack(
      { gap: 8, align: "center" },
      button({ label: "Take one now", onClick: () => void takeNow() }),
      button({
        label: () => (all() ? "Show fewer" : `Show all ${list()?.points.length ?? 0}`),
        hidden: () => (list()?.points.length ?? 0) <= FIRST_POINTS,
        onClick: () => setAll(!all()),
      }),
    ),
    hstack(
      { gap: 10, align: "center", hidden: () => wentBack() === null },
      label({ text: () => (wentBack() ? wentBackLine(wentBack()!, dateTimeText(wentBack()!.taken)) : "") }),
      button({ label: "Undo", onClick: () => void undo() }),
    ),
    label({ text: message, color: "$muted", size: 13, hidden: () => message() === "" }),
  );
  const ask = dialog(
    { hidden: () => confirm() === null, onCancel: () => setConfirm(null), gap: 10, padding: 16, w: 440 },
    label({ text: () => (confirm() ? `Go back to ${dateTimeText(confirm()!.taken)}?` : ""), size: 16, weight: "bold" }),
    muted("Documents you've changed or deleted since go back to how they were then. Anything you've made since stays, and mail isn't touched. You can undo this."),
    hstack(
      { gap: 8 },
      button({ label: "Cancel", onClick: () => setConfirm(null) }),
      button({
        label: "Go back",
        onClick: () => {
          const p = confirm();
          setConfirm(null);
          if (p) void goBack(p);
        },
      }),
    ),
  );
  return { part, dialog: ask };
}

// The backup server: set up with an invite, then a backup daily and on demand,
// encrypted on this device. The recovery code is shown once, at setup, and must be
// typed back before its dialog closes: it's the only way to restore elsewhere.
// Another device joins the same vault with that code and an invite of its own,
// and then the two can sync to-dos through the server.
/** The part, and the recovery-code dialog to put at the section's top level: a
 * dialog floats at its parent's place, and the part is low in the section. */
function offsitePart(offsite: () => OffsiteStatus | null, sync: () => SyncStatus | null): { part: UiNode; codeDialog: UiNode } {
  const [server, setServer] = signal("https://");
  const [invite, setInvite] = signal("");
  const [joinCode, setJoinCode] = signal("");
  const [message, setMessage] = signal("");
  const [setUp, setSetUp] = signal<OffsiteSetUp | null>(null);
  const [typed, setTyped] = signal("");
  const [checking, setChecking] = signal(false);
  const [check, setCheck] = signal("");
  const hour = 60 * 60 * 1000;
  const o = () => offsite();
  const isSetUp = () => o()?.set_up ?? false;
  const words = () => codeWords(setUp()?.recovery_code ?? "");
  const problem = () => typedBackProblem(typed(), words());
  const act = async (doing: string, f: () => Promise<string>) => {
    setMessage(doing);
    try {
      setMessage(await f());
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const settings = (params: { leave_out_mail?: boolean; limit?: number }) =>
    void request("backup", "offsite_settings", params).catch((e: unknown) => setMessage(errorText(e)));
  const startSetup = () =>
    act("Setting up with the server…", async () => {
      const code = joinCode().trim();
      const params = { server: server().trim(), invite: invite().trim(), ...(code ? { recovery_code: code } : {}) };
      const r = await request<OffsiteSetUp>("backup", "offsite_setup", params, { timeoutMs: 120_000 });
      setInvite("");
      setJoinCode("");
      if (code) return "Joined. This device backs up to the same vault, and can sync with the others.";
      setTyped("");
      setSetUp(r);
      return "";
    });
  const syncSettings = (kind: (typeof SYNC_KINDS)[number], on: boolean) =>
    void request("backup", "sync_settings", syncChange(sync(), kind, on)).catch((e: unknown) => setMessage(errorText(e)));
  const syncNow = () =>
    act("Syncing…", async () => {
      const r = await request<SyncRun>("backup", "sync_now", null, { timeoutMs: 10 * 60_000 });
      return `Synced: ${r.sent} sent, ${r.received} received.`;
    });
  const checkCode = () =>
    act("Checking your recovery code…", async () => {
      await request("backup", "offsite_check_code", { recovery_code: check().trim() }, { timeoutMs: 120_000 });
      setCheck("");
      setChecking(false);
      return "That's the right recovery code.";
    });
  const backUpNow = () =>
    act("Backing up to the server…", async () => {
      const r = await request<OffsiteBackedUp>("backup", "offsite_back_up", null, { timeoutMs: 24 * hour });
      return `Backed up: ${bytes(r.bytes_uploaded)} sent.`;
    });
  const part = vstack(
    { gap: 8 },
    label({ text: "Backup server", size: 16, weight: "bold" }),
    muted("Encrypted on this device before it's sent, so the server can't read it. Backs up daily."),
    // Not set up: the server and the invite its owner gave you. Nothing until
    // backupd has said which.
    vstack(
      { gap: 6, hidden: () => o() === null || isSetUp() },
      textField({ placeholder: "https://backup.example.com", value: server, onChange: setServer, w: 360 }),
      hstack(
        { gap: 8, align: "center" },
        textField({ placeholder: "Invite code", value: invite, onChange: setInvite, onSubmit: () => void startSetup(), w: 260 }),
        button({ label: "Set up", onClick: () => void startSetup() }),
      ),
      textField({ placeholder: "Recovery code, to join another device's vault (optional)", value: joinCode, onChange: setJoinCode, w: 440 }),
      muted("Leave it empty for a new vault. To sync with a device that's set up already, type the recovery code it showed, with an invite to the same vault."),
    ),
    // Set up.
    vstack(
      { gap: 6, hidden: () => !isSetUp() },
      label({ text: () => `Backing up to ${o()?.server ?? "…"}` }),
      note(() => {
        const last = o()?.last;
        return last ? lastLine(last, (ms) => `on ${dateTimeText(ms)}`, bytes) : "No backup on the server yet.";
      }),
      label({ text: () => (o()?.busy ? progressLine(o()!.busy!, bytes) : ""), color: "$muted", size: 13, hidden: () => !o()?.busy }),
      progressBar({ value: () => o()?.busy ?? null, text: false, max_w: 360, hidden: () => !o()?.busy }),
      label({ text: () => o()?.error ?? "", color: "$danger", size: 13, hidden: () => !o()?.error }),
      hstack(
        { gap: 8, align: "center" },
        button({ label: "Back up now", onClick: () => void backUpNow() }),
        label({ text: "Upload rate", size: 13 }),
        select({
          options: LIMITS.map(([, l]) => l),
          value: () => limitLabel(o()?.limit ?? 0),
          onChange: (v) => {
            const limit = limitFrom(v);
            if (limit !== undefined) settings({ limit });
          },
        }),
      ),
      toggle({ label: "Include mail", checked: () => !(o()?.leave_out_mail ?? true), onChange: (on) => settings({ leave_out_mail: !on }) }),
      muted("Mail can be fetched again from its server, so it's left out unless you include it."),
      label({ text: "Recovery code", size: 15, weight: "bold" }),
      muted(() => recoveryCodeText(o()?.resets_passwords ?? false)),
      hstack({ hidden: checking }, button({ label: "Check My Code…", onClick: () => setChecking(true) })),
      hstack(
        { gap: 8, align: "center", hidden: () => !checking() },
        textField({ placeholder: "The twelve words", value: check, onChange: setCheck, onSubmit: () => void checkCode(), w: 360 }),
        button({ label: "Check", onClick: () => void checkCode() }),
        button({
          label: "Cancel",
          onClick: () => {
            setCheck("");
            setChecking(false);
          },
        }),
      ),
      label({ text: "Sync", size: 15, weight: "bold" }),
      muted("What's on here syncs every minute with the other devices in this vault, encrypted like backups. They download a photo, song or document when it's opened."),
      ...SYNC_KINDS.map((kind) => toggle({ label: kind.label, checked: () => kindSyncs(sync(), kind), onChange: (on) => syncSettings(kind, on) })),
      hstack({ gap: 8 }, button({ label: "Sync now", hidden: () => !(sync()?.on ?? false), onClick: () => void syncNow() })),
      note(() => {
        const s = sync();
        return s ? syncLine(s, (ms) => dateTimeText(ms)) : "";
      }),
    ),
    note(message),
  );
  const codeDialog = dialog(
    { hidden: () => setUp() === null, gap: 10, padding: 16, w: 480 },
    label({ text: "Your recovery code", size: 16, weight: "bold" }),
    muted("Write these twelve words down. They're the only way to get your backups back, and they won't be shown again."),
    grid(
      { columns: 3, gap: 8 },
      ...Array.from({ length: 12 }, (_, i) => label({ text: () => (words()[i] ? `${i + 1}. ${words()[i]}` : ""), w: 140 })),
    ),
    // The advice in full, which is longer than a small window has room for.
    scroll({ h: 110, w: 440 }, muted(() => setUp()?.advice ?? "")),
    muted("Type it back to show you have it written down:"),
    textField({ placeholder: "The twelve words", value: typed, onChange: setTyped, w: 440 }),
    note(() => (typed().trim() === "" ? "" : (problem() ?? "That's it."))),
    button({
      label: "I've written it down",
      hidden: () => problem() !== null,
      onClick: () => {
        if (problem() === null) setSetUp(null);
      },
    }),
  );
  return { part, codeDialog };
}

/** The About section's table of programs. */
const PROGRAM_COLUMNS: Column[] = [
  { key: "name", title: "Program", width: 110, sortable: true },
  { key: "from", title: "Built from", width: 140, grow: 1, sortable: true },
  { key: "built", title: "Built", width: 165, sortable: true },
  { key: "size", title: "Size", width: 70, align: "right", sortable: true },
  { key: "deployed", title: "", width: 70 },
];

function aboutSection(shown: () => boolean): UiNode {
  const [info, setInfo] = signal<InfoResult | null>(null);
  const [about, setAbout] = signal<AboutResult | null>(null);
  const [screen, setScreen] = signal<ScreenInfo | null>(null);
  const [showCrates, setShowCrates] = signal(false);
  const load = () => {
    void request<InfoResult>("session", "info", null).then(setInfo, () => {});
    void request<AboutResult>("session", "about", null).then(setAbout, () => {});
    void request<ScreenInfo>("compositor", "screen", null).then(setScreen, () => {});
  };
  const i = () => info();
  const crates = () => about()?.crates ?? [];
  const [programSort, setProgramSort] = signal<Sort | undefined>(undefined);
  // The programs on this system, in the order the table is sorted by.
  const programs = () => sortPrograms((about()?.binaries ?? []).filter((b) => b.path), programSort());
  whenShown(shown, load);
  return vstack(
    { gap: 8, hidden: () => !shown() },
    heading("About"),
    label({ text: () => (i() ? `Moxon ${i()!.version}` : "…"), size: 15 }),
    muted(() => (about() ? stampLine(about()!.build) : "")),
    muted(() => (i() ? `${i()!.hostname} · ${i()!.kernel} · ${i()!.machine}` : "")),
    muted(() => (i() ? `Up ${Math.floor(i()!.uptime_secs / 3600)} h ${Math.floor((i()!.uptime_secs % 3600) / 60)} min` : "")),
    subheading("Hardware"),
    muted(() => i()?.model ?? "Model unknown"),
    muted(() => (i()?.memory ? spaceLine("Memory", i()!.memory!) : "")),
    muted(() => (i()?.disk ? spaceLine("Storage", i()!.disk!) : "")),
    muted(() => (screen() ? `Screen: ${screen()!.width} × ${screen()!.height} (logical pixels)` : "")),
    each(
      () => about()?.displays ?? [],
      (d) => d.connector,
      (d) => muted(() => displayLine(d())),
      { gap: 2 },
    ),
    muted(() => (i() ? `Services: ${i()!.services.join(", ")}` : "")),
    subheading("Programs"),
    muted("Each of the system's programs: what it was built from, when, and its size. Deployed means a copy put over the system's, for testing."),
    table(
      {
        count: () => programs().length,
        rowHeight: 24,
        h: 260,
        striped: true,
        columns: PROGRAM_COLUMNS,
        sort: programSort,
        onSort: (key) => setProgramSort(nextSort(untrack(programSort), key)),
      },
      (n) => {
        const b = () => programs()[n];
        return hstack(
          { align: "center" },
          label({ text: () => b()?.name ?? "", size: 13, truncate: true }),
          label({ text: () => (b() ? builtFrom(b()!.build) : ""), size: 13, truncate: true }),
          label({ text: () => (b()?.modified ? momentText(b()!.modified!) : ""), size: 13, color: "$muted", truncate: true }),
          label({ text: () => (b() ? bytes(b()!.bytes ?? 0) : ""), size: 13, color: "$muted", align: "right", truncate: true }),
          label({ text: () => (b()?.deployed ? "Deployed" : ""), size: 13, color: "$muted", truncate: true }),
        );
      },
    ),
    muted(() => {
      const missing = (about()?.binaries ?? []).filter((b) => !b.path).map((b) => b.name);
      return missing.length ? `Not on this system: ${missing.join(", ")}` : "";
    }),
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Third-party crates", weight: "bold", size: 14 }),
      muted(() => (about() ? `${count(crates().length)} in this build` : "")),
      button({ label: () => (showCrates() ? "Hide" : "Show"), onClick: () => setShowCrates(!untrack(showCrates)) }),
    ),
    virtualList(
      { count: () => crates().length, rowHeight: 22, h: 240, w: 420, hidden: () => !showCrates() },
      (n) =>
        hstack(
          { gap: 10, padding: [0, 8] },
          label({ text: () => crates()[n]?.name ?? "", size: 13, grow: 1, truncate: true }),
          muted(() => crates()[n]?.version ?? ""),
        ),
    ),
  );
}

/** The window's id, once it's open. */
let windowId = 0;
/** The window, once it's open: a section can be asked for before that. */
let win: AppWindow | undefined;
/** What the window does by name, set once it's built: a function, so it
 * follows the section shown. */
let actions = (): AppAction[] => [];
win = await openWindow({ title: "Settings", width: 760, height: 600, menu: [{ action: "find" }], actions: () => actions() }, () => {
  const [section, setSection] = signal<Section>("Network");
  // Two sections have a search.
  actions = () =>
    section() === "Date & Time"
      ? [findAction(zoneSearch, "Find Time Zone")]
      : [findAction(shortcutSearch, "Find Shortcut", { enabled: section() === "Keyboard" })];
  // Links to a section (a help page's `settings:bluetooth`, Mail's Settings…) open it
  // here, and the window comes forward: it may be open behind the others.
  const stopOpens = opens.onOpen(
    () => {},
    undefined,
    (url) => {
      const s = sectionFor(url);
      if (s) setSection(s);
      void win?.raise();
    },
  );
  // Still listening, or watching anything, it would go on with no window, and show what
  // it was sent nowhere.
  onCleanup(stopOpens);
  // The sections as a list, each with its icon, the one shown selected.
  const nav = vstack(
    { padding: [10, 6] },
    virtualList(
      {
        count: SECTIONS.length,
        rowHeight: NAV_ROW,
        grow: 1,
        selectable: "single",
        selected: () => [SECTIONS.indexOf(section())],
        onSelectionChange: (rows) => {
          const s = SECTIONS[rows[0]];
          if (s) setSection(s);
        },
      },
      (i) =>
        hstack(
          { gap: 10, align: "center", padding: [0, 10] },
          icon({ name: SECTION_ICONS[SECTIONS[i]], color: "$muted" }),
          label({ text: SECTIONS[i], grow: 1, truncate: true }),
        ),
    ),
  );
  const pane = (s: Section) => () => section() === s;
  const content = scroll(
    { padding: 16, grow: 1 },
    vstack({ hidden: () => section() !== "Network" }, network()),
    bluetoothSection(pane("Bluetooth")),
    printersSection(pane("Printers")),
    appsSection(pane("Apps")),
    permissionsSection(pane("Permissions")),
    displaySection(pane("Display")),
    desktopSection(pane("Desktop")),
    coloursSection(pane("Colours")),
    soundSection(pane("Sound")),
    mouseSection(pane("Mouse")),
    keyboardSection(pane("Keyboard"), () => windowId),
    dateTimeSection(pane("Date & Time")),
    languageSection(pane("Language")),
    locationSection(pane("Location")),
    webSection(pane("Web")),
    mailSection(pane("Mail")),
    chatSection(pane("Chat")),
    storageSection(pane("Storage")),
    backupSection(pane("Backup")),
    serversSection(pane("Servers")),
    aboutSection(pane("About")),
  );
  return split({ ratio: 0.22, grow: 1 }, nav, content);
});
windowId = win.id;
