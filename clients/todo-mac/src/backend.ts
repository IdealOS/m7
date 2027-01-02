// What the window asks of the app: the Rust side's commands and events under
// Tauri (src-tauri/src/lib.rs), or documents in memory for tests and for
// running the window alone in a browser.

import { spliced } from "../../../apps/editor/src/text.ts";
import { deviceName } from "./device.ts";
import { LIBRARY_TYPES, libraryTitle } from "./library.ts";
import type { Kind, Next, Page } from "./library.ts";
import { charsOf, merge } from "./merge.ts";
import type { Doc } from "./sdk-types.ts";
import type { WidgetTap } from "./widget.ts";

export type Patch = Record<string, unknown>;

/** Texts by field. */
export type Texts = Record<string, string>;

export interface LastSync {
  at: number;
  sent: number;
  received: number;
  changed: number;
  skipped: number;
  /** Files it learned the whereabouts of. */
  files: number;
}

export interface SyncStatus {
  joined: boolean;
  server?: string;
  busy: boolean;
  last?: LastSync;
  error?: string;
}

export interface JoinParams {
  server: string;
  invite: string;
  recoveryCode: string;
  name: string;
}

/** An edit to a note's title or body. Positions count characters (code points), not UTF-16 units. */
export interface Splice {
  id: string;
  field: "title" | "body";
  /** The text the positions are in, as the database last gave it. */
  base: string;
  at: number;
  delete: number;
  insert: string;
}

export interface Spliced {
  /** False if the text was no longer `base`: nothing was edited. */
  applied: boolean;
  /** The note as it is now. */
  doc: Doc;
}

/** A deleted note, which can be brought back. */
export interface DeletedNote {
  id: string;
  title?: string;
  /** When it was deleted, in ms since the Unix epoch. */
  at: number;
}

/** A view a query can read, and its columns. */
export interface View {
  name: string;
  columns: string[];
}

export interface QueryResult {
  columns: string[];
  rows: unknown[][];
  /** There were more rows than it gives. */
  truncated: boolean;
}

/** How much of a document's file has been downloaded, in bytes. */
export interface FileProgress {
  id: string;
  done: number;
  total: number;
}

/** The edge of the Mac's screen that leads to the device. */
export type Edge = "left" | "right" | "top" | "bottom";

/** A device the mouse and keyboard can be lent to. */
export interface Device {
  /** What tells it from any other. */
  key: string;
  name: string;
}

/** How far sharing the mouse and keyboard has got (src-tauri/src/control/mod.rs). */
export type Stage =
  | "off"
  | "join"
  | "permission"
  | "looking"
  | "choose"
  | "connecting"
  | "waiting"
  | "ready"
  | "controlling"
  | "changed"
  | "refused";

export interface ControlStatus {
  on: boolean;
  edge: Edge;
  /** The device chosen. */
  device?: Device;
  /** Those on the network. */
  found: Device[];
  stage: Stage;
  /** What went wrong, or why the pointer came back. */
  why?: string;
}

export interface ControlChange {
  on?: boolean;
  edge?: Edge;
  /** The key of one of those found. */
  device?: string;
}

/** Someone in a conversation. */
export interface Person {
  /** Their number or email address. */
  address: string;
  /** What the Mac's contacts call them. */
  name?: string;
}

/** A conversation in the Mac's Messages (src-tauri/src/messages/mod.rs). */
export interface Conversation {
  /** The person's number or address, or the group's id. */
  id: string;
  /** What a group was named, if it was. */
  name: string | null;
  group: boolean;
  /** The others in it. */
  people: Person[];
  /** iMessage, SMS or RCS. */
  service: string;
  /** When its last message was sent. */
  last: number;
  /** It's among those that are passed on now. */
  shared: boolean;
  /** The user left it out of all. */
  except?: boolean;
}

/** How far passing them on has got (src-tauri/src/messages/link.rs). */
export type MessageStage =
  | "off"
  | "join"
  | "unread"
  | "looking"
  | "choose"
  | "connecting"
  | "waiting"
  | "passing"
  | "ready"
  | "changed"
  | "refused"
  | "old";

export interface MessageSharing {
  on: boolean;
  /** All with anything recent are shared, those to come too, rather than chosen ones. */
  all: boolean;
  /** There are more than can be shared. */
  over: boolean;
  /** Whether macOS lets this app read them; unknown while it's off. */
  access: "unknown" | "allowed" | "denied" | "missing" | "failed";
  /** Whether macOS lets this app read the names in the user's contacts. */
  contacts: "unasked" | "allowed" | "refused";
  conversations: Conversation[];
  /** The device they're shown on. */
  device: Device | null;
  /** That device may have this Mac send messages. */
  replies: boolean;
  /** Whether macOS lets this app send with Messages; unknown while that's closed, or there are no replies. */
  sending: "unknown" | "unasked" | "allowed" | "refused";
  /** Those on the network. */
  found: Device[];
  stage: MessageStage;
  /** How many messages were sent, while they're being sent. */
  progress: { sent: number; of: number };
  /** The names of devices that still have what's no longer shared with them. */
  holding: string[];
  /** What went wrong last. */
  why: string | null;
}

export interface MessageChange {
  on?: boolean;
  all?: boolean;
  /** The ids of conversations to share, or not to. */
  share?: string[];
  unshare?: string[];
  /** Another device may not send until the user says so. */
  device?: Device;
  replies?: boolean;
}

/** A file on its way to the device. */
export interface SendingFile {
  id: string;
  name: string;
  size: number;
  /** When it was added. */
  at: number;
  /** It's on the backup server: the device's turn. */
  uploaded: boolean;
  /** Why the device couldn't import it. */
  error?: string;
}

export interface Outbox {
  /** The newest first. One the device has imported is gone. */
  files: SendingFile[];
  /** Why files just added weren't. */
  refused: string[];
  /** Why the last upload failed. */
  problem?: string;
}

/** Where to pick files from. Only an iPhone keeps its photos apart. */
export type PickFrom = "photos" | "files";

/** The device's news feeds (src-tauri/src/feeds.rs). */
export interface FeedDocs {
  feeds: Doc[];
  /** The newest first, without their articles. */
  items: Doc[];
}

/** What to change of feeds' items. */
export interface Marks {
  read?: boolean;
  starred?: boolean;
}

/** Files are over the window, went away again, or were added (dropped or picked). */
export type Dragged = "over" | "gone" | "added";

export interface Backend {
  /** The document types it syncs. */
  types(): Promise<string[]>;
  /** Every to-do, project and area. */
  docs(): Promise<Doc[]>;
  notes(): Promise<Doc[]>;
  splice(edit: Splice): Promise<Spliced>;
  create(type: string, data: Patch): Promise<Doc>;
  /** Change a to-do, project or area, or a note's tags and format. A text in `patch` that was typed
   * in place of the one in `base` is merged with what the field holds by now. */
  update(id: string, patch: Patch, base?: Texts): Promise<Doc>;
  remove(id: string): Promise<void>;
  /** The notes deleted here or on another device, the latest first. */
  deletedNotes(): Promise<DeletedNote[]>;
  /** Bring back a deleted note, as it was. */
  bringBack(id: string): Promise<Doc>;
  status(): Promise<SyncStatus>;
  join(p: JoinParams): Promise<SyncStatus>;
  /** Leave the vault, deleting everything here. Fails if changes here can't be sent first, or the
   * server can't be told, unless `anyway`. The window starts afresh. */
  leave(anyway: boolean): Promise<void>;
  syncNow(): Promise<void>;
  /** The library's documents of `kind`, a page at a time; `within` an album or playlist, only what's in it. */
  library(kind: Kind, within?: string, next?: Next): Promise<Page>;
  searchLibrary(kind: Kind, text: string): Promise<Doc[]>;
  /** A document of any type the window can show. */
  libraryDoc(id: string): Promise<Doc | null>;
  views(): Promise<View[]>;
  /** The answer to a query that only reads. */
  query(sql: string): Promise<QueryResult>;
  /** The device's news feeds. */
  feeds(): Promise<FeedDocs>;
  /** An item's article, as the device keeps it (article.ts); null if it has none. */
  article(id: string): Promise<unknown>;
  /** Subscribe to the feed at a web address. The device fetches it once it has synced. */
  subscribe(url: string): Promise<Doc>;
  unsubscribe(id: string): Promise<void>;
  /** Mark items read or starred, or not. */
  markItems(ids: readonly string[], marks: Marks): Promise<void>;
  /** Where the picture that's blob `hash` can be loaded from. It's downloaded if it isn't here. */
  pictureUrl(hash: string): string;
  /** Download what's shown of a photo large, so its picture loads at once. */
  fetchPicture(id: string): Promise<void>;
  /** Open a document's file in its Mac app, or show it in the Finder. */
  openFile(id: string, inFinder: boolean): Promise<void>;
  /** Open a web or email address in its own app. */
  openLink(url: string): Promise<void>;
  onFileProgress(f: (p: FileProgress) => void): () => void;
  sending(): Promise<Outbox>;
  /** Ask which files to send, and send them. Done once there's nothing left to fetch: on an iPhone,
   * photos may come from iCloud first. */
  pickFiles(from: PickFrom): Promise<void>;
  /** Stop sending a file, or put away one the device couldn't import. */
  stopSending(id: string): Promise<void>;
  clearRefused(): Promise<void>;
  onSendingChanged(f: () => void): () => void;
  /** Whether files were added since this was last asked, as when they start the app. */
  filesAdded(): Promise<boolean>;
  onFilesDragged(f: (d: Dragged) => void): () => void;
  /** Calls `f` when sync brought changes in; returns a function that stops it. */
  onDocsChanged(f: () => void): () => void;
  onSyncStatus(f: (s: SyncStatus) => void): () => void;
  /** Sharing the mouse and keyboard; null where there's none to share, as on an iPhone. */
  control(): Promise<ControlStatus | null>;
  /** How it stands afterwards comes by `onControlStatus`, in order. */
  setControl(change: ControlChange): Promise<void>;
  /** Show where macOS lets this app have the mouse and keyboard. */
  askForControl(): Promise<void>;
  onControlStatus(f: (s: ControlStatus) => void): () => void;
  /** A command was picked from the Mac's menus: its id. */
  onMenu(f: (id: string) => void): () => void;
  /** Sharing the Mac's messages; null where there are none, as on an iPhone. */
  messageSharing(): Promise<MessageSharing | null>;
  setMessageSharing(change: MessageChange): Promise<void>;
  /** Show where macOS lets this app read them. */
  askForMessages(): Promise<void>;
  /** Have macOS ask whether this app may send with Messages, or show where to allow it. */
  askToSend(): Promise<void>;
  /** Have macOS ask for the names in the user's contacts. */
  askForNames(): Promise<void>;
  /** Calls `f` when how it stands has changed. */
  onMessageSharing(f: () => void): () => void;
  /** Whether there are widgets that show to-dos, as on an iPhone. */
  hasWidgets: boolean;
  /** Have the widgets show `tasks`: a `WidgetTasks` (widget.ts), as JSON. */
  showInWidgets(tasks: string): Promise<void>;
  /** What was last tapped in a widget, once. */
  widgetTap(): Promise<WidgetTap | null>;
  /** Calls `f` when there's a tap to ask for. */
  onWidgetTap(f: () => void): () => void;
}

/** Under Tauri: the app's commands. */
export async function tauriBackend(): Promise<Backend> {
  const { invoke } = await import("@tauri-apps/api/core");
  const { listen } = await import("@tauri-apps/api/event");
  const subscribe = <T>(event: string, f: (payload: T) => void) => {
    const stop = listen<T>(event, (e) => f(e.payload));
    return () => void stop.then((un) => un());
  };
  return {
    types: () => invoke<string[]>("types"),
    docs: () => invoke<Doc[]>("docs"),
    notes: () => invoke<Doc[]>("notes"),
    splice: (edit) => invoke<Spliced>("splice", { edit }),
    create: (docType, data) => invoke<Doc>("create", { docType, data }),
    update: (id, patch, base = {}) => invoke<Doc>("update", { id, patch, base }),
    remove: async (id) => {
      await invoke("delete", { id });
    },
    deletedNotes: () => invoke<DeletedNote[]>("deleted_notes"),
    bringBack: (id) => invoke<Doc>("bring_back", { id }),
    status: () => invoke<SyncStatus>("status"),
    join: (p) => invoke<SyncStatus>("join", { ...p }),
    leave: async (anyway) => {
      await invoke("leave", { anyway });
      window.location.reload();
    },
    syncNow: async () => {
      await invoke("sync_now");
    },
    library: (kind, within, next) => invoke<Page>("library", { kind, within, next }),
    searchLibrary: (kind, text) => invoke<Doc[]>("search_library", { kind, text }),
    libraryDoc: (id) => invoke<Doc | null>("library_doc", { id }),
    views: () => invoke<View[]>("views"),
    query: (sql) => invoke<QueryResult>("query", { sql }),
    feeds: () => invoke<FeedDocs>("feeds"),
    article: (id) => invoke<unknown>("article", { id }),
    subscribe: (url) => invoke<Doc>("subscribe", { url }),
    unsubscribe: async (id) => {
      await invoke("unsubscribe", { id });
    },
    markItems: async (ids, marks) => {
      await invoke("mark_items", { ids, marks });
    },
    pictureUrl: (hash) => `library://localhost/${hash}`,
    fetchPicture: async (id) => {
      await invoke("fetch_picture", { id });
    },
    openFile: async (id, inFinder) => {
      await invoke("open_file", { id, inFinder });
    },
    openLink: async (url) => {
      await invoke("open_link", { url });
    },
    onFileProgress: (f) => subscribe<FileProgress>("file-progress", f),
    sending: () => invoke<Outbox>("sending"),
    pickFiles: async (from) => {
      await invoke("pick_files", { from });
    },
    stopSending: async (id) => {
      await invoke("stop_sending", { id });
    },
    clearRefused: async () => {
      await invoke("clear_refused");
    },
    onSendingChanged: (f) => subscribe<null>("sending-changed", () => f()),
    filesAdded: () => invoke<boolean>("files_added"),
    onFilesDragged: (f) => subscribe<Dragged>("files-dragged", f),
    onDocsChanged: (f) => subscribe<null>("docs-changed", () => f()),
    onSyncStatus: (f) => subscribe<SyncStatus>("sync-status", f),
    // Only a Mac's build has the command.
    control: () => invoke<ControlStatus>("control_status").catch(() => null),
    setControl: async (change) => {
      await invoke("set_control", { change });
    },
    askForControl: async () => {
      await invoke("ask_for_control");
    },
    onControlStatus: (f) => subscribe<ControlStatus>("control-status", f),
    onMenu: (f) => subscribe<string>("menu", f),
    messageSharing: () => invoke<MessageSharing>("message_sharing").catch(() => null),
    setMessageSharing: async (change) => {
      await invoke("set_message_sharing", { change });
    },
    askForMessages: async () => {
      await invoke("ask_for_messages");
    },
    askToSend: async () => {
      await invoke("ask_to_send");
    },
    askForNames: async () => {
      await invoke("ask_for_names");
    },
    onMessageSharing: (f) => subscribe<null>("message-sharing", () => f()),
    hasWidgets: deviceName() !== "Mac",
    showInWidgets: async (tasks) => {
      await invoke("show_in_widgets", { tasks });
    },
    widgetTap: () => invoke<WidgetTap | null>("widget_tap"),
    onWidgetTap: (f) => subscribe<null>("widget-tap", () => f()),
  };
}

const NOTE = "TextDocument";
/** What says a file is on its way to the device. */
export const SENT_FILE = "SentFile";
/** A news feed the device subscribes to, and one of its entries. */
export const FEED = "Feed";
const FEED_ITEM = "FeedItem";
const TODO_TYPES = ["Todo", "Project", "Area"];
/** A note's fields that `update` sets. */
const NOTE_FIELDS = ["tags", "format", "archived", "project"];

/** What the library needs besides documents, when they're in memory. */
export interface MemoryLibrary {
  /** Pictures' addresses, by hash. */
  pictures?: Record<string, string>;
  views?: View[];
  /** Answers a query, or throws saying why not. */
  answer?: (sql: string, docs: Doc[]) => QueryResult;
  /** Documents in a page. */
  page?: number;
}

const OF_KIND: Record<Kind, string[]> = {
  everything: LIBRARY_TYPES,
  photos: ["Image"],
  documents: ["Document"],
  music: ["Track"],
  videos: ["Video"],
  albums: ["Album"],
  playlists: ["Playlist"],
};

export interface MemoryBackend extends Backend {
  /** A change from another device: as if sync had just brought it in. */
  receive(id: string, patch: Patch | null): void;
  /** Sharing the mouse and keyboard has got here. */
  controlIs(s: Partial<ControlStatus>): void;
  /** Whether macOS lets the app read messages, and the conversations there are. */
  messagesAre(s: Partial<MessageSharing>): void;
  /** The files on their way are these now. */
  setOutbox(o: Outbox): void;
  drag(d: Dragged): void;
  /** What the widgets show now, as JSON. */
  inWidgets(): string | null;
  /** Something was tapped in a widget. */
  tapWidget(tap: WidgetTap): void;
}

/** Documents in memory: tests, and the window alone in a browser (`npm run dev`). */
export function memoryBackend(
  seed: Doc[] = [],
  now: () => number = Date.now,
  library: MemoryLibrary = {},
  devices: Device[] = [],
): MemoryBackend {
  const docs = new Map(seed.map((d) => [d.id, structuredClone(d)]));
  const gone = new Map<string, { doc: Doc; at: number }>();
  let outbox: Outbox = { files: [], refused: [] };
  const statusListeners = new Set<(s: SyncStatus) => void>();
  const sendingListeners = new Set<() => void>();
  const dragListeners = new Set<(d: Dragged) => void>();
  const tapListeners = new Set<() => void>();
  let tapped: WidgetTap | null = null;
  let inWidgets: string | null = null;
  const setOutbox = (o: Outbox) => {
    outbox = o;
    for (const f of sendingListeners) f();
  };
  let n = 0;
  const id = () => `0193a0a0-0000-7000-8000-${String(++n).padStart(12, "0")}`;
  const merged = (data: Patch, patch: Patch) => {
    // null removes a field, as the database's update does.
    const all = Object.entries({ ...data, ...patch });
    return Object.fromEntries(all.filter(([, v]) => v !== null));
  };
  const every = (wanted: (d: Doc) => boolean) => [...docs.values()].filter(wanted).map((d) => structuredClone(d));
  const change = (d: Doc, patch: Patch) => {
    const next = { ...d, updated: now(), data: merged(d.data, patch) };
    docs.set(d.id, next);
    return structuredClone(next);
  };
  const listeners = new Set<() => void>();
  const ofKind = (kind: Kind) => {
    const taken = (d: Doc) => (typeof d.data.taken === "number" ? d.data.taken : 0);
    const found = every((d) => OF_KIND[kind].includes(d.type));
    if (kind === "photos") return found.sort((a, b) => taken(b) - taken(a));
    const byTitle = kind === "music" || kind === "albums" || kind === "playlists";
    return found.sort((a, b) =>
      byTitle ? libraryTitle(a).localeCompare(libraryTitle(b)) : b.created - a.created || (a.id < b.id ? 1 : -1),
    );
  };
  /** The documents an album or playlist links to. */
  const inside = (id: string) => {
    const { photos, tracks } = docs.get(id)?.data ?? {};
    const links = (photos ?? tracks ?? []) as { $link: string }[];
    return links.flatMap(({ $link }) => every((d) => d.id === $link));
  };
  let status: SyncStatus = { joined: false, busy: false };
  let control: ControlStatus = { on: false, edge: "right", found: [], stage: "off" };
  const watchers = new Set<(s: ControlStatus) => void>();
  let messages: MessageSharing = {
    ...{ on: false, all: false, over: false, access: "allowed", contacts: "allowed", conversations: [] },
    ...{ replies: false, sending: "unasked" },
    ...{ device: null, found: devices, stage: "off", progress: { sent: 0, of: 0 }, holding: [], why: null },
  };
  /** The conversations chosen one by one, and those left out of all. */
  const [chosen, except] = [new Set<string>(), new Set<string>()];
  const messageWatchers = new Set<() => void>();
  const controlIs = (s: Partial<ControlStatus>) => {
    control = { ...control, ...s };
    for (const f of watchers) f(control);
  };
  return {
    types: async () => [...TODO_TYPES, NOTE, ...LIBRARY_TYPES, SENT_FILE, FEED, FEED_ITEM],
    feeds: async () => ({
      feeds: every((d) => d.type === FEED),
      items: every((d) => d.type === FEED_ITEM)
        .map((d) => ({ ...d, data: merged(d.data, { htmlTree: null }) }))
        .sort((a, b) => Number(b.data.date) - Number(a.data.date)),
    }),
    article: async (docId) => {
      const d = docs.get(docId);
      if (d?.type !== FEED_ITEM) throw new Error("That article isn't here any more.");
      return structuredClone(d.data.htmlTree ?? null);
    },
    subscribe: async (url) => {
      const d: Doc = { id: id(), type: FEED, created: now(), updated: now(), data: { url } };
      docs.set(d.id, d);
      return structuredClone(d);
    },
    unsubscribe: async (docId) => void docs.delete(docId),
    markItems: async (ids, marks) => {
      for (const i of ids) {
        const d = docs.get(i);
        if (d?.type === FEED_ITEM) change(d, { ...marks });
      }
    },
    sending: async () => structuredClone(outbox),
    pickFiles: async () => {},
    filesAdded: async () => false,
    stopSending: async (id) => setOutbox({ ...outbox, files: outbox.files.filter((f) => f.id !== id) }),
    clearRefused: async () => setOutbox({ ...outbox, refused: [] }),
    onSendingChanged: (f) => {
      sendingListeners.add(f);
      return () => void sendingListeners.delete(f);
    },
    onFilesDragged: (f) => {
      dragListeners.add(f);
      return () => void dragListeners.delete(f);
    },
    setOutbox,
    drag: (d) => {
      for (const f of dragListeners) f(d);
    },
    hasWidgets: true,
    showInWidgets: async (tasks) => void (inWidgets = tasks),
    widgetTap: async () => {
      const tap = tapped;
      tapped = null;
      return tap;
    },
    onWidgetTap: (f) => {
      tapListeners.add(f);
      return () => void tapListeners.delete(f);
    },
    inWidgets: () => inWidgets,
    tapWidget: (tap) => {
      tapped = tap;
      for (const f of tapListeners) f();
    },
    docs: async () => every((d) => TODO_TYPES.includes(d.type)),
    notes: async () => every((d) => d.type === NOTE && !("remote" in d.data)),
    splice: async ({ id, field, base, at, delete: del, insert }) => {
      const d = docs.get(id);
      if (!d) throw new Error(`no document ${id}`);
      if ((d.data[field] ?? "") !== base) return { applied: false, doc: structuredClone(d) };
      return { applied: true, doc: change(d, { [field]: spliced(base, at, del, insert) }) };
    },
    receive: (id, patch) => {
      const d = docs.get(id);
      if (patch === null) docs.delete(id);
      else if (d) change(d, patch);
      for (const f of listeners) f();
    },
    create: async (type, data) => {
      const t = now();
      const d: Doc = { id: id(), type, created: t, updated: t, data: merged({}, data) };
      docs.set(d.id, d);
      return structuredClone(d);
    },
    update: async (docId, patch, base = {}) => {
      const d = docs.get(docId);
      if (!d) throw new Error(`no document ${docId}`);
      if (d.type === NOTE) {
        if ("remote" in d.data) throw new Error("this app doesn't change files on a server");
        const other = Object.keys(patch).find((k) => !NOTE_FIELDS.includes(k));
        if (other) throw new Error(`this app doesn't set a note's ${other}`);
      } else if (!TODO_TYPES.includes(d.type)) throw new Error(`this app doesn't change ${d.type} documents`);
      const texts = Object.entries(base).flatMap(([k, was]) => {
        const [mine, theirs] = [patch[k], d.data[k]];
        if (typeof mine !== "string" || typeof theirs !== "string") return [];
        return [[k, merge(charsOf(was), charsOf(mine), charsOf(theirs)).chars.join("")]];
      });
      return change(d, { ...patch, ...Object.fromEntries(texts) });
    },
    remove: async (docId) => {
      const d = docs.get(docId);
      if (!d) throw new Error(`no document ${docId}`);
      docs.delete(docId);
      gone.set(docId, { doc: d, at: now() });
    },
    deletedNotes: async () =>
      [...gone.values()]
        .filter(({ doc }) => doc.type === NOTE)
        .map(({ doc, at }) => ({ id: doc.id, title: String(doc.data.title ?? "") || undefined, at }))
        .reverse(),
    bringBack: async (id) => {
      const was = gone.get(id);
      if (!was) throw new Error("that note can't be brought back any more");
      gone.delete(id);
      docs.set(id, was.doc);
      return structuredClone(was.doc);
    },
    library: async (kind, within, next) => {
      const all = within ? inside(within) : ofKind(kind);
      const from = next?.at ?? 0;
      const to = from + (library.page ?? 120);
      return { docs: all.slice(from, to), next: to < all.length ? { at: to } : undefined };
    },
    searchLibrary: async (kind, text) => {
      const words = text.toLowerCase().split(/\s+/).filter(Boolean);
      const said = (d: Doc) =>
        Object.values(d.data)
          .filter((v) => typeof v === "string")
          .join(" ")
          .toLowerCase();
      return ofKind(kind).filter((d) =>
        words.every((w) =>
          said(d)
            .split(/\W+/)
            .some((s) => s.startsWith(w)),
        ),
      );
    },
    libraryDoc: async (id) => structuredClone(docs.get(id)) ?? null,
    views: async () => library.views ?? [],
    query: async (sql) => {
      if (!library.answer) throw new Error("There's nothing to query.");
      return library.answer(
        sql,
        every(() => true),
      );
    },
    pictureUrl: (hash) => library.pictures?.[hash] ?? `data:,${hash}`,
    fetchPicture: async () => {},
    openFile: async () => {
      throw new Error("These are samples, with no files to open.");
    },
    openLink: async (url) => void window.open(url, "_blank", "noopener"),
    onFileProgress: () => () => {},
    status: async () => status,
    join: async (p) => {
      if (!p.server.startsWith("https://")) throw new Error("the backup server's address must start with https://");
      status = { joined: true, server: p.server, busy: false };
      for (const f of statusListeners) f(status);
      return status;
    },
    leave: async () => {
      docs.clear();
      status = { joined: false, busy: false };
      for (const f of statusListeners) f(status);
      for (const f of listeners) f();
    },
    syncNow: async () => {},
    onDocsChanged: (f) => {
      listeners.add(f);
      return () => void listeners.delete(f);
    },
    onSyncStatus: (f) => {
      statusListeners.add(f);
      return () => void statusListeners.delete(f);
    },
    control: async () => control,
    // Every device allows it at once.
    setControl: async ({ on = control.on, edge = control.edge, device: key }) => {
      const device = devices.find((d) => d.key === key) ?? control.device;
      controlIs({ on, edge, device, found: devices, stage: !on ? "off" : device ? "ready" : "choose" });
    },
    askForControl: async () => {},
    onMenu: () => () => undefined,
    onControlStatus: (f) => {
      watchers.add(f);
      return () => void watchers.delete(f);
    },
    controlIs: (s) => void controlIs(s),
    messageSharing: async () => {
      const now = structuredClone(messages);
      if (!now.on) return { ...now, access: "unknown", conversations: [], stage: "off" };
      if (now.access !== "allowed") return { ...now, conversations: [] };
      if (now.contacts !== "allowed") for (const p of now.conversations.flatMap((c) => c.people)) delete p.name;
      return now;
    },
    // Every device allows it, and has them at once.
    setMessageSharing: async ({ on, all, share = [], unshare = [], device = messages.device, replies }) => {
      all ??= messages.all;
      on ??= messages.on;
      const may = (replies ?? messages.replies) && on && device !== null && device.key === messages.device?.key;
      const since = now() - 30 * 24 * 3600 * 1000;
      for (const id of [...share, ...unshare]) {
        const yes = share.includes(id);
        if (yes) except.delete(id);
        else if (all) except.add(id);
        if (!yes) chosen.delete(id);
        else if (!all) chosen.add(id);
      }
      const conversations = messages.conversations.map((c) => ({
        ...c,
        shared: all ? c.last >= since && !except.has(c.id) : chosen.has(c.id),
        except: all && except.has(c.id),
      }));
      messages = { ...messages, on, all, conversations, device, replies: may, stage: device ? "ready" : "choose" };
      // The user says yes to macOS too, if it hasn't asked before.
      if (replies && may && messages.sending === "unasked") messages.sending = "allowed";
    },
    askForMessages: async () => {},
    askToSend: async () => {},
    // The user says yes.
    askForNames: async () => {
      messages = { ...messages, contacts: "allowed" };
    },
    messagesAre: (s) => {
      for (const c of s.conversations ?? []) if (c.shared) chosen.add(c.id);
      messages = { ...messages, ...s };
      for (const f of messageWatchers) f();
    },
    onMessageSharing: (f) => {
      messageWatchers.add(f);
      return () => void messageWatchers.delete(f);
    },
  };
}
