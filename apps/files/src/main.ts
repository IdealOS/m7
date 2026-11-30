// Files: browse a USB drive or a share on another computer and import from it,
// through importd.
//
// USB drives plugged in show as buttons along the top (looked for every few
// seconds); one click opens a drive. Computers sharing files on the network
// (found with Bonjour) show below them; one click starts its share's address.
// Or type a share as smb://user@computer/Share and open it. If importd has no
// password for that user on that computer, the page asks for one once (importd
// keeps it in secretsd). Folders open with a click; tick files or folders and
// import them, or import the folder you're in. Progress shows as it goes, and a
// finished import can be taken back in one step: it's one change set.

import {
  button,
  checkbox,
  each,
  hstack,
  label,
  onCleanup,
  openWindow,
  request,
  scroll,
  signal,
  textField,
  vstack,
  type BrowseResult,
  type Entry,
  type ImportStatus,
  type DrivesResult,
  type Source,
  type UsbDrive,
  type Computer,
  type ComputersResult,
} from "@idealos/sdk";
import { describe, driveName, inside, loginOf, parseSource, progress, shareStart, topOf, trail, up } from "./places.ts";

const IMPORT = "import";
/** Opening a big folder or starting a big import can take a while over the network. */
const SLOW = { timeoutMs: 120_000 };
/** How often to look for USB drives plugged in or taken out. */
const DRIVES_EVERY_MS = 3000;
/** How often to ask the network which computers share files (each look takes a second or two). */
const COMPUTERS_EVERY_MS = 15_000;

type Failure = Error & { code?: string };

await openWindow({ title: "Files", width: 760, height: 560 }, () => {
  const [address, setAddress] = signal("");
  const [source, setSource] = signal<Source | null>(null);
  const [path, setPath] = signal("");
  const [entries, setEntries] = signal<Entry[]>([]);
  const [chosen, setChosen] = signal<ReadonlySet<string>>(new Set());
  const [needsLogin, setNeedsLogin] = signal(false);
  const [password, setPassword] = signal("");
  const [message, setMessage] = signal("");
  const [status, setStatus] = signal<ImportStatus | null>(null);
  const [undone, setUndone] = signal(false);
  const [drives, setDrives] = signal<UsbDrive[]>([]);
  const [computers, setComputers] = signal<Computer[]>([]);
  // Computers sharing files, looked for while the window is open; only a change is set.
  const lookForComputers = () =>
    request<ComputersResult>(IMPORT, "computers", null, SLOW).then(
      (r) => {
        if (JSON.stringify(r.computers) !== JSON.stringify(computers())) setComputers(r.computers);
      },
      () => {},
    );
  void lookForComputers();
  const computersTimer = setInterval(() => void lookForComputers(), COMPUTERS_EVERY_MS);
  onCleanup(() => clearInterval(computersTimer));
  const startShare = (c: Computer) => {
    setAddress(shareStart(c));
    setMessage(`Put your account on ${c.name} in place of “you”, and the share's name at the end, then Open.`);
  };

  // USB drives, looked for while the window is open. Only a change is set, so the
  // buttons aren't rebuilt every time.
  const lookForDrives = () =>
    request<DrivesResult>(IMPORT, "drives").then((r) => {
      const now = JSON.stringify(r.drives);
      if (now !== JSON.stringify(drives())) setDrives(r.drives);
    }, () => {});
  void lookForDrives();
  const drivesTimer = setInterval(() => void lookForDrives(), DRIVES_EVERY_MS);
  onCleanup(() => clearInterval(drivesTimer));

  const open = async (src: Source, p: string) => {
    setMessage("Opening…");
    try {
      const r = await request<BrowseResult>(IMPORT, "browse", { source: src, path: p }, SLOW);
      setSource(src);
      setPath(p);
      setEntries(r.entries);
      setChosen(new Set<string>());
      setNeedsLogin(false);
      setMessage(r.entries.length === 0 ? "This folder is empty." : "");
    } catch (e) {
      const f = e as Failure;
      setNeedsLogin(f.code === "unreachable" && /log in|refused/.test(f.message));
      setMessage(f.message);
    }
  };

  const connect = () => {
    const s = parseSource(address());
    if (!s) return setMessage("Type a share as smb://you@computer/Share");
    void open(s, "");
  };

  const login = async () => {
    const s = parseSource(address());
    const who = s && loginOf(s);
    if (!s || !who) return;
    try {
      await request(IMPORT, "login", { ...who, password: password() });
      setPassword("");
      await open(s, "");
    } catch (e) {
      setMessage((e as Error).message);
    }
  };

  // Follow an import while it runs.
  let timer = -1;
  const follow = () => {
    clearInterval(timer);
    timer = setInterval(() => {
      request<ImportStatus>(IMPORT, "status").then((s) => {
        setStatus(s);
        if (!s.running) clearInterval(timer);
      }, (e: Error) => setMessage(e.message));
    }, 500);
  };
  onCleanup(() => clearInterval(timer));
  // One may be running already (started earlier, or from osctl).
  request<ImportStatus>(IMPORT, "status").then((s) => {
    setStatus(s);
    if (s.running) follow();
  }, (e: Error) => setMessage(e.message));

  const start = async () => {
    const src = source();
    if (!src) return;
    const picked = [...chosen()];
    const paths = picked.length > 0 ? picked.map((n) => inside(path(), n)) : [path()];
    try {
      setUndone(false);
      setStatus(await request<ImportStatus>(IMPORT, "import", { source: src, paths }, SLOW));
      follow();
    } catch (e) {
      setMessage((e as Error).message);
    }
  };

  const undo = async () => {
    const set = status()?.change_set;
    if (set === undefined) return;
    try {
      await request(IMPORT, "undo", { change_set: set });
      setUndone(true);
    } catch (e) {
      setMessage((e as Error).message);
    }
  };

  const toggle = (name: string, on: boolean) =>
    setChosen((c) => {
      const next = new Set(c);
      if (on) next.add(name);
      else next.delete(name);
      return next;
    });

  const top = () => {
    const s = source();
    return s === null ? "" : topOf(s, drives());
  };
  const running = () => status()?.running === true;

  return vstack(
    { padding: 12, gap: 8, grow: 1 },
    hstack(
      { gap: 8, align: "center", hidden: () => drives().length === 0 },
      label({ text: "USB drives", color: "$muted", size: 12 }),
      each(
        drives,
        (d) => d.serial,
        (d) => button({ label: () => driveName(d()), onClick: () => void open({ drive: { serial: d().serial } }, "") }),
        { gap: 8 },
      ),
    ),
    hstack(
      { gap: 8, align: "center", hidden: () => computers().length === 0 },
      label({ text: "On the network", color: "$muted", size: 12 }),
      each(
        computers,
        (c) => c.name + c.host,
        (c) => button({ icon: "monitor", label: () => c().name, onClick: () => startShare(c()) }),
        { gap: 8 },
      ),
    ),
    hstack(
      { gap: 8, align: "center" },
      textField({ placeholder: "smb://you@computer/Share", value: address, onChange: setAddress, onSubmit: connect, grow: 1 }),
      button({ label: "Open", class: "primary", onClick: connect }),
    ),
    hstack(
      { gap: 8, align: "center", hidden: () => !needsLogin() },
      label({
        text: () => {
          const s = parseSource(address());
          const who = s && loginOf(s);
          return who ? `Password for ${who.user} on ${who.host}` : "Password";
        },
      }),
      textField({ secret: true, value: password, onChange: setPassword, onSubmit: () => void login(), grow: 1 }),
      button({ label: "Log in", onClick: () => void login() }),
    ),
    label({ text: message, color: "$muted", hidden: () => !message() }),
    hstack(
      { gap: 8, align: "center", hidden: () => source() === null },
      button({ label: "Up", hidden: () => path() === "", onClick: () => void open(source()!, up(path())) }),
      label({ text: () => trail(path(), top()), grow: 1, weight: "bold" }),
      label({ text: () => `${entries().length} item${entries().length === 1 ? "" : "s"}`, color: "$muted", size: 12 }),
    ),
    scroll(
      { grow: 1, gap: 2 },
      each(
        entries,
        (e) => e.name,
        (e) =>
          hstack(
            { gap: 8, align: "center" },
            checkbox({ checked: () => chosen().has(e().name), onChange: (on) => toggle(e().name, on) }),
            e().kind === "folder"
              ? button({ label: () => e().name, onClick: () => void open(source()!, inside(path(), e().name)) })
              : label({ text: () => e().name }),
            label({ text: "", grow: 1 }),
            label({ text: () => describe(e()), color: "$muted", size: 12 }),
          ),
        { gap: 2 },
      ),
    ),
    hstack(
      { gap: 8, align: "center", hidden: () => source() === null },
      button({
        label: () => (running() ? "Importing…" : chosen().size > 0 ? `Import ${chosen().size} selected` : "Import this folder"),
        class: "primary",
        onClick: () => void (running() ? undefined : start()),
      }),
      label({ text: () => (undone() ? "Import undone." : status() ? progress(status()!) : ""), grow: 1, size: 13 }),
      button({
        label: "Undo import",
        hidden: () => running() || undone() || status()?.change_set === undefined,
        onClick: () => void undo(),
      }),
    ),
  );
});
