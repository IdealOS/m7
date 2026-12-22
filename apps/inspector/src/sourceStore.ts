// The Source tab's state: the chosen window's app's source files, and the one
// shown, which is where the chosen node was made, or a file picked from the
// list. Asked of devd where it runs (a Mac's desktop), which reads the repository
// as it is now, and of the compositor otherwise, which reads what the app was
// installed with.

import {
  DEV_SERVICE,
  request,
  signal,
  untrack,
  type InspectSourceParams,
  type InspectSourceResult,
  type RequestError,
  type SourceFilesParams,
  type SourceFilesResult,
  type SourceReadParams,
  type SourceReadResult,
} from "@idealos/sdk";
import {
  fileName,
  installedAt,
  installedListing,
  joinPath,
  parsePlace,
  repoListing,
  sameTarget,
  type Listing,
  type NodePlace,
  type Shown,
  type SourceTarget,
} from "./source.ts";

/** Something that went wrong, or (`plain`) just isn't there to show. */
export interface Problem {
  text: string;
  plain: boolean;
}

export interface SourceStore {
  /** The app's own files, or null before they're read (or with none to show). */
  listing: () => Listing | null;
  /** Why there are no files, until there are. */
  noFiles: () => Problem | null;
  /** The file shown, or null before one is chosen or read. */
  shown: () => Shown | null;
  /** Why the file asked for last isn't shown. */
  noFile: () => Problem | null;
  loading: () => boolean;
  /** Follow `target`; with undefined (the tab doesn't show), stay as it was. */
  watch: (target: SourceTarget | undefined) => void;
  /** Show the app's file `path`. */
  open: (path: string) => void;
  /** Read it all again (the file was edited, say). */
  reload: () => void;
}

/** What to show: a file from the list, or where a node was made. */
type Wanted = { path: string } | { place: NodePlace };

/** The compositor's code for an app with no source to read. */
const NO_SOURCE = "no_source";

function problem(e: unknown): Problem {
  const { code, message } = e as Partial<RequestError>;
  if (code === NO_SOURCE) return { text: message ?? "", plain: true };
  return { text: `Couldn't read the source: ${message ?? String(e)}`, plain: false };
}

export function createSourceStore(): SourceStore {
  const [listing, setListing] = signal<Listing | null>(null);
  const [noFiles, setNoFiles] = signal<Problem | null>(null);
  const [shown, setShown] = signal<Shown | null>(null);
  const [noFile, setNoFile] = signal<Problem | null>(null);
  const [loading, setLoading] = signal(false);
  let target: SourceTarget | undefined;
  let wanted: Wanted | undefined;
  // Answers about a window or file no longer looked at are dropped.
  let listAsked = 0;
  let fileAsked = 0;

  const files = (window: number, file?: string) =>
    request<SourceFilesResult>(DEV_SERVICE, "source_files", { window, file } satisfies SourceFilesParams);
  const installed = (window: number, file?: string) =>
    request<InspectSourceResult>("compositor", "inspect_source", { window, file } satisfies InspectSourceParams);

  async function list(window: number, dev: boolean) {
    const n = ++listAsked;
    try {
      const l = dev ? repoListing(await files(window)) : installedListing(await installed(window));
      if (n !== listAsked) return;
      setListing(l);
      setNoFiles(null);
    } catch (e) {
      if (n !== listAsked) return;
      setListing(null);
      setNoFiles(problem(e));
    }
  }

  async function read(window: number, dev: boolean, want: Wanted): Promise<Shown> {
    if ("place" in want) {
      if (dev) {
        const params: SourceReadParams = { window, node: want.place.node };
        const r = await request<SourceReadResult>(DEV_SERVICE, "source_read", params);
        return { path: joinPath(r.app, r.file), text: r.text, line: r.line, stale: r.stale ?? false };
      }
      const at = parsePlace(want.place.src);
      if (!at) throw { code: NO_SOURCE, message: "This node's place is in a JavaScript bundle, which has no source files. Restart the app to run the copy installed now." };
      return installedAt(want.place, at, (await installed(window, at.file)).text ?? "");
    }
    if (!dev) return { path: want.path, text: (await installed(window, want.path)).text ?? "", stale: false };
    const l = untrack(listing);
    const r = await files(window, l ? fileName(l, want.path) : want.path);
    return { path: want.path, text: r.text ?? "", stale: false };
  }

  async function show(want: Wanted | undefined) {
    const n = ++fileAsked;
    wanted = want;
    const window = target?.window;
    if (!want || !target || window === undefined) {
      setShown(null);
      setNoFile(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    try {
      const s = await read(window, target.dev, want);
      if (n !== fileAsked) return;
      setShown(s);
      setNoFile(null);
    } catch (e) {
      if (n !== fileAsked) return;
      setShown(null);
      setNoFile(problem(e));
    } finally {
      if (n === fileAsked) setLoading(false);
    }
  }

  // Untracked: called from an effect, which shouldn't follow what this sets.
  function watch(to: SourceTarget | undefined) {
    untrack(() => {
      if (!to || sameTarget(target, to)) return;
      const moved = target?.window !== to.window || target?.dev !== to.dev;
      target = to;
      if (moved) {
        setListing(null);
        setNoFiles(null);
        if (to.window === undefined) listAsked++;
        else void list(to.window, to.dev);
      }
      void show(to.place && { place: to.place });
    });
  }

  return {
    listing,
    noFiles,
    shown,
    noFile,
    loading,
    watch,
    open: (path) => void show({ path }),
    reload: () => {
      if (target?.window === undefined) return;
      void list(target.window, target.dev);
      if (wanted) void show(wanted);
    },
  };
}
