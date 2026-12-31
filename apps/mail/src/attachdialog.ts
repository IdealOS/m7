// The Attach dialog of a message: files from the database (documents, pictures,
// and what Writer and Sheets saved), a USB drive or a network share. A share is
// one on a computer the user has logged in to in Files; this asks for no
// passwords. importd reads a drive's or share's file in as a blob; nothing is
// imported.

import {
  button,
  db,
  dialog,
  each,
  hstack,
  icon,
  image,
  label,
  onCleanup,
  request,
  signal,
  textControl,
  textField,
  untrack,
  virtualList,
  vstack,
  type BlobInfo,
  type BrowseResult,
  type ComputersResult,
  type CopiedFile,
  type DrivesResult,
  type LoginsResult,
  type SharesResult,
  type Source,
  type UiNode,
  type UsbDrive,
} from "moxonkit";
import { loginFor, reachOf, trail, up } from "../../files/src/places.ts";
import { countText } from "../../../sdk/src/count.ts";
import { docPicks, DOCUMENT_TYPES, entryPicks, matching, PICK_FIELDS, placesOf, type OpenShare, type Pick, type Place } from "./attach.ts";
import { tooMuch, type DraftFile } from "./mail.ts";

/** Reading a big folder or file can take a while over the network. */
const SLOW = { timeoutMs: 120_000 };
/** How often to look for USB drives while it's open. */
const DRIVES_EVERY_MS = 3000;
/** Most documents of one type listed. */
const MOST = 1000;
const ROW = 40;
const PLACE_ROW = 30;

export interface AttachProps {
  /** The files the message has now. */
  have: () => readonly DraftFile[];
  add: (files: DraftFile[]) => void;
}

/** The dialog: `node` makes it, inside the window's build function, and `show` opens it. */
export function attachDialog(props: AttachProps): { node: () => UiNode; show: () => void } {
  const [shown, setShown] = signal(false);
  const [drives, setDrives] = signal<UsbDrive[]>([]);
  const [shares, setShares] = signal<OpenShare[]>([]);
  const places = () => placesOf(drives(), shares());
  const [placeKey, setPlaceKey] = signal("documents");
  const place = (): Place => places().find((p) => p.key === placeKey()) ?? places()[0]!;
  const [path, setPath] = signal("");
  // What's listed; null while it's being read.
  const [picks, setPicks] = signal<Pick[] | null>(null);
  const [full, setFull] = signal(false);
  const [search, setSearch] = signal("");
  const [chosen, setChosen] = signal<ReadonlySet<string>>(new Set());
  const [problem, setProblem] = signal("");
  const [adding, setAdding] = signal(false);
  const field = textControl();

  const rows = () => matching(picks() ?? [], search());
  // Those chosen stay so while a search hides them.
  const files = () => (picks() ?? []).filter((p) => chosen().has(p.key) && !("folder" in p.from));

  /** List folder `at` of the place with key `key`. */
  let asked = 0;
  const list = (key: string, at = "") => {
    const n = ++asked;
    setPlaceKey(key);
    setPath(at);
    setPicks(null);
    setFull(false);
    setSearch("");
    setChosen(new Set<string>());
    setProblem("");
    untrack(() => read(place(), at)).then(
      (found) => n === asked && setPicks(found),
      (e: Error) => {
        if (n !== asked) return;
        setPicks([]);
        setProblem(e.message);
      },
    );
  };
  const read = async (p: Place, at: string): Promise<Pick[]> => {
    if (p.kind === "source") {
      const r = await request<BrowseResult>("import", "browse", { source: p.source, path: at }, SLOW);
      return entryPicks(at, r.entries, Date.now());
    }
    const types = p.kind === "pictures" ? ["Image"] : DOCUMENT_TYPES;
    const found = await Promise.all(types.map((type) => db.query({ type, orderBy: [["$updated", "desc"]], limit: MOST, fields: PICK_FIELDS })));
    setFull(found.some((docs) => docs.length === MOST));
    return docPicks(found.flat(), Date.now());
  };

  // Which showing this is: what an earlier one asked for doesn't count.
  let showing = 0;
  let timer: number | undefined;
  const lookForDrives = () =>
    request<DrivesResult>("import", "drives").then(
      (r) => {
        if (JSON.stringify(r.drives) === JSON.stringify(untrack(drives))) return;
        setDrives(r.drives);
        // The one being looked at was taken out.
        if (untrack(() => place().key !== placeKey())) list("documents");
      },
      () => {},
    );
  const lookForShares = async (n: number) => {
    const [{ logins }, { computers }] = await Promise.all([
      request<LoginsResult>("import", "logins"),
      request<ComputersResult>("import", "computers", null, SLOW),
    ]);
    await Promise.all(
      computers.map(async (c) => {
        const login = loginFor(c, logins);
        if (!login) return;
        const reach = reachOf(c);
        const r = await request<SharesResult>("import", "shares", { ...reach, user: login.user }, SLOW);
        if (n !== showing) return;
        const found = r.shares.map((share): OpenShare => ({ computer: c.name, login, ...(reach.port ? { port: reach.port } : {}), share }));
        setShares((s) => [...s, ...found]);
      }).map((p) => p.catch(() => {})), // a computer that's asleep offers nothing
    );
  };

  const show = () => {
    if (untrack(shown)) return;
    const n = ++showing;
    setShares([]);
    setShown(true);
    list("documents");
    void lookForDrives();
    timer = setInterval(() => void lookForDrives(), DRIVES_EVERY_MS);
    lookForShares(n).catch(() => {});
    setTimeout(() => field.focus(), 0);
  };
  const close = () => {
    if (timer !== undefined) clearInterval(timer);
    timer = undefined;
    showing++;
    asked++;
    setAdding(false);
    setShown(false);
  };

  /** Pick `p`'s file: db's own, or read in from where it is. */
  const fetched = async (p: Pick, source: Source | undefined): Promise<DraftFile> => {
    if ("file" in p.from) {
      const { file } = p.from;
      if (file.size !== undefined) return file;
      const { size } = await request<BlobInfo>("db", "blob_info", { hash: file.blob });
      return { ...file, size };
    }
    if (!("path" in p.from) || !source) throw new Error("it isn't a file");
    const f = await request<CopiedFile>("import", "copy_file", { source, path: p.from.path }, SLOW);
    return { name: f.name, type: f.mime, blob: f.blob, size: f.size };
  };
  const attach = async (which: readonly Pick[]) => {
    if (adding()) return;
    if (which.length === 0) return setProblem("Choose a file to attach.");
    // Said before a big file is read over the network, if its size is known.
    const over = tooMuch([...props.have(), ...which]);
    if (over) return setProblem(over);
    const n = showing;
    const p = place();
    setAdding(true);
    setProblem("");
    const got: DraftFile[] = [];
    for (const pick of which) {
      try {
        got.push(await fetched(pick, p.kind === "source" ? p.source : undefined));
      } catch (e) {
        if (n === showing) {
          setAdding(false);
          setProblem(`${pick.name} couldn't be attached: ${(e as Error).message}`);
        }
        return;
      }
      if (n !== showing) return; // cancelled meanwhile
    }
    const now = tooMuch([...props.have(), ...got]);
    if (now) {
      setAdding(false);
      return setProblem(now);
    }
    props.add(got);
    close();
  };
  const activate = (p: Pick | undefined) => {
    if (!p) return;
    if ("folder" in p.from) list(placeKey(), p.from.folder);
    else void attach([p]);
  };

  const node = () => {
    onCleanup(close); // the window may close with this open
    return view();
  };
  const placeRow = (i: number) => {
    const p = () => places()[i];
    return hstack(
      { gap: 8, align: "center", padding: [0, 8], hidden: () => !p() },
      icon({ name: () => p()?.icon ?? "", color: "$muted" }),
      label({ text: () => p()?.name ?? "", truncate: true, grow: 1, size: 13 }),
    );
  };
  const row = (i: number) => {
    const p = () => rows()[i];
    return hstack(
      { gap: 10, align: "center", padding: [0, 10], hidden: () => !p() },
      hstack(
        { w: 32, justify: "center" },
        each(() => [p()?.thumb ?? ""].filter(Boolean), (t) => t, (t) => image({ w: 32, h: 32, fit: "cover", blob: t })),
        icon({ name: () => p()?.icon ?? "", color: () => (p() && "folder" in p()!.from ? "$accent" : "$muted"), hidden: () => !!p()?.thumb }),
      ),
      label({ text: () => p()?.name ?? "", truncate: true, grow: 1 }),
      label({ text: () => p()?.detail ?? "", size: 12, color: "$muted" }),
    );
  };
  const said = () => {
    if (picks() === null) return "Loading…";
    if (rows().length > 0) return full() ? `Only the newest ${MOST} are listed.` : "";
    if (problem()) return "";
    if (search()) return "Nothing by that name.";
    const kind = place().kind;
    return kind === "source" ? "This is empty." : kind === "pictures" ? "No pictures yet." : "No documents yet. PDFs, and files saved in Writer and Sheets, are listed here.";
  };

  const view = () => dialog(
    { hidden: () => !shown(), onCancel: close, gap: 10, padding: 16, w: 620, h: 440 },
    hstack(
      { gap: 10, align: "center" },
      label({ text: "Attach Files", size: 18, weight: "bold", grow: 1 }),
      textField({ search: true, control: field, placeholder: "Search this list", w: 220, value: search, onChange: setSearch }),
    ),
    hstack(
      { gap: 12, grow: 1, align: "stretch" },
      vstack(
        { w: 210 },
        virtualList(
          {
            count: () => places().length,
            rowHeight: PLACE_ROW,
            grow: 1,
            selectable: "single",
            selected: () => [places().findIndex((p) => p.key === place().key)],
            onSelectionChange: ([i]) => {
              const p = i === undefined ? undefined : places()[i];
              if (p && (p.key !== placeKey() || path())) list(p.key);
            },
          },
          placeRow,
        ),
      ),
      vstack(
        { grow: 1, gap: 6 },
        hstack(
          { gap: 6, align: "center", hidden: () => path() === "" },
          button({ icon: "arrow-left", label: "Back", class: "flat", onClick: () => list(placeKey(), up(path())) }),
          label({ text: () => trail(path(), place().name), color: "$muted", size: 13, truncate: true, grow: 1 }),
        ),
        label({ text: said, color: "$muted", size: 13, hidden: () => said() === "" }),
        virtualList(
          {
            count: () => rows().length,
            rowHeight: ROW,
            grow: 1,
            selectable: "multiple",
            selected: () => rows().flatMap((p, i) => (chosen().has(p.key) ? [i] : [])),
            onSelectionChange: (is) => {
              setProblem("");
              const listed = new Set(rows().map((p) => p.key));
              const hidden = [...chosen()].filter((k) => !listed.has(k));
              setChosen(new Set([...hidden, ...is.flatMap((i) => rows()[i]?.key ?? [])]));
            },
            onActivate: (i) => activate(rows()[i]),
          },
          row,
        ),
      ),
    ),
    label({ text: problem, class: "err", hidden: () => problem() === "" }),
    hstack(
      { gap: 8, justify: "end", align: "center" },
      label({ text: () => (files().length > 0 ? `${countText(files().length, "file", "files")} chosen` : ""), color: "$muted", size: 13, grow: 1 }),
      button({ label: "Cancel", onClick: close }),
      button({ label: () => (adding() ? "Attaching…" : "Attach"), class: "primary", onClick: () => void attach(files()) }),
    ),
  );
  return { node, show };
}
