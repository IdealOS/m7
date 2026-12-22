// Import…: choose another password manager's export on a USB drive or a shared
// folder, see what it would bring, and take it into the vault. importd reads the
// file (and keeps no copy of it), exports.ts makes logins of it, and the vault
// decides which are new.

import {
  button,
  checkbox,
  dialog,
  hstack,
  icon,
  label,
  memo,
  request,
  signal,
  virtualList,
  vstack,
  type BrowseResult,
  type DrivesResult,
  type Entry,
  type ImportedLogins,
  type LoginsResult,
  type SharesResult,
  type Source,
  type TextFile,
  type UiNode,
} from "@idealos/sdk";
import { type Export, maybeExport, readExport } from "./exports.ts";
import { leftOutText, planLines, resultText } from "./importing.ts";
import { SERVICE } from "./logins.ts";

const IMPORT = "import";
/** Mounting a share or a drive can take a while. */
const SLOW = { timeoutMs: 60_000 };

/** A drive or a shared folder. */
interface Place {
  name: string;
  icon: string;
  source: Source;
}

/** A chosen file, read, and what importing it would do. */
interface Plan {
  file: string;
  /** Where it is: its source, and its path there. */
  source: Source;
  path: string;
  found: Export;
  would: ImportedLogins;
}

export interface Importer {
  open: () => void;
  /** Close it and forget what was read (the vault was locked). */
  close: () => void;
  node: UiNode;
}

/** `onDone` hears that logins came in, `onFail` of an error from the vault, which
 * it answers true if that ends the import (the vault is locked). */
export function importer(onDone: () => void, onFail: (err: unknown) => boolean): Importer {
  const [shown, setShown] = signal(false);
  const [places, setPlaces] = signal<Place[]>([]);
  const [place, setPlace] = signal<Place | null>(null);
  const [path, setPath] = signal<string[]>([]);
  const [entries, setEntries] = signal<Entry[]>([]);
  const [picked, setPicked] = signal(-1);
  const [plan, setPlan] = signal<Plan | null>(null);
  const [replace, setReplace] = signal(false);
  const [did, setDid] = signal<ImportedLogins | null>(null);
  /** The file was deleted, after the import. */
  const [deleted, setDeleted] = signal(false);
  const [busy, setBusy] = signal("");
  const [problem, setProblem] = signal("");
  // Whatever is still under way when it's closed, or gone back from, is dropped.
  let turn = 0;

  const rows = memo(() =>
    place()
      ? entries().map((e) => ({ name: e.name, icon: e.kind === "folder" ? "folder" : "file-text" }))
      : places().map((p) => ({ name: p.name, icon: p.icon })),
  );
  const choosing = () => plan() === null && did() === null;

  const reset = () => {
    turn++;
    setPlaces([]);
    setPlace(null);
    setPath([]);
    setEntries([]);
    setPicked(-1);
    setPlan(null);
    setReplace(false);
    setDid(null);
    setDeleted(false);
    setBusy("");
    setProblem("");
  };
  const close = () => {
    setShown(false);
    reset();
  };

  /** Do `work`, saying `what` meanwhile; its result is used only if nothing else was started. */
  const run = async (what: string, work: () => Promise<() => void>) => {
    const mine = ++turn;
    setBusy(what);
    setProblem("");
    try {
      const then = await work();
      if (mine === turn) then();
    } catch (err) {
      if (mine !== turn) return;
      if (onFail(err)) return close();
      setProblem((err as Error).message);
    } finally {
      if (mine === turn) setBusy("");
    }
  };

  const look = () =>
    run("Looking for drives and shared folders…", async () => {
      const [drives, logins] = await Promise.all([
        request<DrivesResult>(IMPORT, "drives"),
        // Computers logged in to in Files; without any, or without secretsd, just drives.
        request<LoginsResult>(IMPORT, "logins").catch((): LoginsResult => ({ logins: [] })),
      ]);
      const found: Place[] = drives.drives.map((d) => ({
        name: d.label ?? "USB drive",
        icon: "usb",
        source: { drive: { serial: d.serial } },
      }));
      const shares = await Promise.all(
        logins.logins.map(async ({ host, user }) => {
          // A computer that's off has none.
          const r = await request<SharesResult>(IMPORT, "shares", { host, user }, { timeoutMs: 15_000 }).catch(() => null);
          return (r?.shares ?? []).map((s): Place => ({
            name: `${s.name} on ${host}`,
            icon: "server",
            source: { share: { host, user, share: s.name } },
          }));
        }),
      );
      return () => {
        setPlaces([...found, ...shares.flat()]);
        setPicked(-1);
      };
    });

  const browse = (at: Place, folders: string[]) =>
    run("Opening the folder…", async () => {
      const r = await request<BrowseResult>(IMPORT, "browse", { source: at.source, path: folders.join("/") }, SLOW);
      return () => {
        setPlace(at);
        setPath(folders);
        setEntries(r.entries.filter((e) => e.kind === "folder" || maybeExport(e.name)));
        setPicked(-1);
      };
    });

  const read = (at: Place, file: string) =>
    run("Reading the file…", async () => {
      const whole = [...path(), file].join("/");
      const { text } = await request<TextFile>(IMPORT, "read_text", { source: at.source, path: whole }, SLOW);
      const found = readExport(text);
      const would = await request<ImportedLogins>(SERVICE, "import", { logins: found.logins, preview: true }, SLOW);
      return () => setPlan({ file, source: at.source, path: whole, found, would });
    });

  const openRow = (i: number) => {
    if (busy()) return;
    const at = place();
    if (!at) {
      const p = places()[i];
      if (p) void browse(p, []);
      return;
    }
    const e = entries()[i];
    if (!e) return;
    if (e.kind === "folder") void browse(at, [...path(), e.name]);
    else void read(at, e.name);
  };

  const back = () => {
    const at = place();
    if (plan()) {
      turn++;
      setPlan(null);
      setReplace(false);
      setBusy("");
      setProblem("");
    } else if (at && path().length > 0) void browse(at, path().slice(0, -1));
    else {
      setPlace(null);
      setEntries([]);
      void look();
    }
  };

  const take = () => {
    const p = plan();
    if (!p || busy()) return;
    void run("Importing…", async () => {
      const r = await request<ImportedLogins>(SERVICE, "import", { logins: p.found.logins, replace: replace() }, SLOW);
      onDone();
      return () => {
        setDid(r);
        // The passwords read aren't needed any more.
        setPlan({ ...p, found: { ...p.found, logins: [] } });
      };
    });
  };

  /** The file's drive, if it's on one: files on other computers are only read. */
  const serial = () => {
    const s = plan()?.source;
    return s && "drive" in s ? s.drive.serial : null;
  };
  const deleteFile = () => {
    const p = plan();
    const on = serial();
    if (!p || !on || busy()) return;
    void run("Deleting the file…", async () => {
      await request(IMPORT, "delete_text", { serial: on, path: p.path }, SLOW);
      return () => setDeleted(true);
    });
  };

  const row = (i: number) =>
    hstack(
      { gap: 10, align: "center", padding: [0, 10], hidden: () => rows()[i] === undefined },
      icon({ name: () => rows()[i]?.icon ?? "folder", size: 16, color: "$muted" }),
      label({ text: () => rows()[i]?.name ?? "", grow: 1, truncate: true }),
    );
  const nothingHere = () => {
    if (busy() || problem() || rows().length > 0) return "";
    return place()
      ? "No folders or .csv and .json files here."
      : "Plug in a USB drive with the file on it. For a folder another computer shares, log in to that computer in Files first.";
  };
  const chooser = vstack(
    { gap: 10, hidden: () => !choosing() },
    label({
      text: "Export your passwords from Apple Passwords, Chrome, Firefox, Bitwarden or 1Password as a .csv file (or Bitwarden's .json), then choose it here.",
      color: "$muted",
      size: 13,
      max_w: 480,
    }),
    hstack(
      { gap: 8, align: "center", hidden: () => place() === null },
      button({ icon: "chevron-left", label: "Back", onClick: back }),
      label({ text: () => [place()?.name ?? "", ...path()].join(" › "), weight: "bold", grow: 1, truncate: true }),
    ),
    vstack(
      { h: 220, class: "files" },
      vstack({ padding: 14, hidden: () => nothingHere() === "" }, label({ text: nothingHere, color: "$muted", size: 13, max_w: 440 })),
      virtualList(
        {
          count: () => rows().length,
          rowHeight: 32,
          grow: 1,
          selectable: "single",
          selected: () => (picked() >= 0 ? [picked()] : []),
          onSelectionChange: (r) => setPicked(r[0] ?? -1),
          onActivate: openRow,
          hidden: () => rows().length === 0,
        },
        row,
      ),
    ),
  );

  const lines = () => (plan() ? planLines(plan()!.would, replace()) : []);
  const unsure = () => plan()?.would.unsure.length ?? 0;
  const preview = vstack(
    { gap: 10, hidden: () => plan() === null || did() !== null },
    label({ text: () => `${plan()?.found.from ?? ""}: ${plan()?.file ?? ""}`, weight: "bold", truncate: true }),
    // At most one line of each kind.
    ...[0, 1, 2, 3, 4].map((i) => label({ text: () => lines()[i] ?? "", max_w: 480, hidden: () => lines()[i] === undefined })),
    checkbox({
      label: "Use the file's passwords for the ones that differ",
      checked: replace,
      onChange: setReplace,
      hidden: () => unsure() === 0,
    }),
    label({
      text: () => (plan() ? leftOutText(plan()!.found) : ""),
      color: "$muted",
      size: 13,
      max_w: 480,
      hidden: () => !plan() || leftOutText(plan()!.found) === "",
    }),
  );

  const finished = vstack(
    { gap: 10, hidden: () => did() === null },
    label({ text: () => (did() ? resultText(did()!) : ""), max_w: 480 }),
    label({
      text: () => {
        const file = plan()?.file ?? "the file";
        if (deleted()) return `${file} is deleted from the drive. If there's a copy on the computer it came from, delete that too.`;
        const how = serial() ? "Delete" : "On the computer it's on, delete";
        return `${how} ${file} now: anyone who opens it can read every password in it.`;
      },
      class: () => (deleted() ? "" : "err"),
      max_w: 480,
    }),
  );

  const wouldDo = () => {
    const w = plan()?.would;
    return w ? w.added + w.updated + (replace() ? w.unsure.length : 0) : 0;
  };
  const node = dialog(
    { hidden: () => !shown(), onCancel: close, gap: 14, padding: 20, w: 520 },
    label({ text: () => (did() ? "Passwords imported" : "Import passwords"), size: 18, weight: "bold" }),
    chooser,
    preview,
    finished,
    label({ text: () => problem() || busy(), class: () => (problem() ? "err" : ""), max_w: 480, hidden: () => problem() === "" && busy() === "" }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Back", onClick: back, hidden: () => plan() === null || did() !== null }),
      button({ label: "Cancel", onClick: close, hidden: () => did() !== null }),
      button({ label: "Open", class: "primary", onClick: () => openRow(picked()), hidden: () => !choosing() }),
      button({ label: "Import", class: "primary", onClick: take, hidden: () => wouldDo() === 0 || did() !== null }),
      button({ label: "Delete File", class: "danger", onClick: deleteFile, hidden: () => did() === null || deleted() || serial() === null }),
      button({ label: "Done", class: "primary", onClick: close, hidden: () => did() === null }),
    ),
  );

  return {
    open: () => {
      reset();
      setShown(true);
      void look();
    },
    close,
    node,
  };
}
