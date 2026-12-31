// The bus as the page gives it to the SDK (`__moxon`), and the services behind
// it: the compositor (compositor.ts), the database (db.ts, in memory) and
// stand-ins for the rest. A request to a service or method with no stand-in is
// refused with `unavailable`, and said once in the console, so an app that
// handles a missing service shows how it does.

import { BusError, type Doc, type MemDb, type Query } from "./db.ts";
import { clipboard, type OpenParams, setClipboard, Win, windows } from "./compositor.ts";

type Request = (params: unknown) => unknown;
type Stream = (params: unknown, part: (p: unknown) => void, end: (error?: BusError, result?: unknown) => void) => () => void;

export interface Bus {
  request(to: string, method: string, params: unknown): Promise<unknown>;
  stream(to: string, method: string, params: unknown, onPart: (p: unknown) => void, onEnd: (e?: Error, r?: unknown) => void): () => void;
  exit(code?: number): void;
  app?: string;
}

export interface Context {
  db: MemDb;
  desktop: HTMLElement;
  appId: string;
  appName: string;
  /** The stand-ins' answers an app's setup or the page overrides: `"service.method"` to a result. */
  answers: Record<string, unknown>;
}

/** `d` as `find` and `search` give it: its title and the fields asked for. */
function hitOf(d: Doc, matched: "title" | "body", fields: readonly string[] = []) {
  const title = [d.data.title, d.data.name, d.data.subject, d.data.key].find((t) => typeof t === "string" && t !== "");
  const data = Object.fromEntries(fields.filter((f) => f in d.data).map((f) => [f, d.data[f]]));
  return { id: d.id, type: d.type, updated: d.updated, matched, title: title ?? d.id, data };
}

/** The services, and a bus to them. */
export function makeBus(ctx: Context): Bus {
  const { requests, streams } = services(ctx);
  const warned = new Set<string>();
  const missing = (to: string, method: string) => {
    const key = `${to}.${method}`;
    if (!warned.has(key)) {
      warned.add(key);
      console.info(`web-host: no stand-in for ${key}`);
    }
    return new BusError("unavailable", `web-host has no stand-in for ${key}`);
  };
  const busError = (e: unknown) => (e instanceof BusError ? e : new BusError("internal", e instanceof Error ? e.message : String(e)));
  return {
    app: ctx.appId,
    request(to, method, params) {
      const key = `${to}.${method}`;
      if (key in ctx.answers) return Promise.resolve(structuredClone(ctx.answers[key]));
      const r = requests[key];
      if (!r) return Promise.reject(missing(to, method));
      try {
        return Promise.resolve(r(params)).catch((e) => Promise.reject(busError(e)));
      } catch (e) {
        return Promise.reject(busError(e));
      }
    },
    stream(to, method, params, onPart, onEnd) {
      const s = streams[`${to}.${method}`];
      if (!s) {
        const e = missing(to, method);
        queueMicrotask(() => onEnd(e));
        return () => {};
      }
      let open = true;
      let cancel = () => {};
      // Parts arrive as messages would: after the call returns.
      queueMicrotask(() => {
        if (!open) return;
        cancel = s(
          params,
          (p) => open && onPart(structuredClone(p)),
          (e, r) => {
            if (!open) return;
            open = false;
            onEnd(e, r);
          },
        );
      });
      return () => {
        if (!open) return;
        open = false;
        cancel();
      };
    },
    exit(code = 0) {
      console.info(`web-host: the app exited (${code})`);
      for (const w of windows.values()) w.close();
    },
  };
}

function services(ctx: Context): { requests: Record<string, Request>; streams: Record<string, Stream> } {
  const { db } = ctx;
  const win = (params: unknown): Win => {
    const id = (params as { window?: number })?.window;
    const w = id === undefined ? undefined : windows.get(id);
    if (!w) throw new BusError("not_found", `no window ${id}`);
    return w;
  };
  const p = <T>(params: unknown) => (params ?? {}) as T;
  const requests: Record<string, Request> = {
    // The compositor.
    "compositor.commit": (params) => {
      win(params).commit(p<{ ops: never[] }>(params).ops ?? []);
      return null;
    },
    "compositor.set_style": (params) => {
      win(params).setStyle(p<{ style: string | null }>(params).style);
      return { errors: [] };
    },
    "compositor.check_style": () => ({ errors: [] }),
    "compositor.raise_window": (params) => {
      win(params).raise();
      return { raised: true };
    },
    "compositor.answer_close": () => null,
    "compositor.get_clipboard": () => clipboard(),
    "compositor.set_clipboard": (params) => {
      setClipboard(p<{ text: string }>(params));
      return null;
    },
    "compositor.screen": () => ({ width: innerWidth, height: innerHeight, workspaces: 1, workspace: 1, scale: devicePixelRatio, frames: { fps: 60, avg_ms: 2.4, max_ms: 5.1 } }),
    "compositor.system_style": async () => ({ css: await (await fetch("/crates/compositor/src/system.css?raw")).text(), fonts: ["Space Grotesk", "Space Mono", "Inter"], icons: [] }),
    "compositor.prompt": () => ({ allow: true }),
    "compositor.window_actions": () => ({ actions: [] }),
    "compositor.activate": () => null,

    // The database.
    "db.query": (params) => ({ docs: db.query(params as Query) }),
    "db.get": (params) => db.get(p<{ id: string }>(params).id),
    "db.create": (params) => db.create(p<{ type: string }>(params).type, p<{ data: Record<string, unknown> }>(params).data),
    "db.update": (params) => db.update(p<{ id: string }>(params).id, p<{ patch: Record<string, unknown> }>(params).patch),
    "db.delete": (params) => ({ change_set: db.remove(p<{ id: string }>(params).id) }),
    // Documents here have no history or files, so erasing is removing.
    "db.erase": (params) => {
      const e = p<{ ids: string[]; dry_run?: boolean }>(params);
      const ids = [...new Set(e.ids)];
      for (const id of ids) db.get(id);
      if (!e.dry_run) for (const id of ids) db.remove(id);
      return { docs: ids.length, bytes: 0, blobs: 0, blob_bytes: 0 };
    },
    "db.splice": (params) => {
      const s = p<{ id: string; path: string; at: number; delete: number; insert: string }>(params);
      return { change_set: db.splice(s.id, s.path, s.at, s.delete, s.insert) };
    },
    "db.undo": (params) => ({ change_set: db.undo(p<{ change_set: number }>(params).change_set) }),
    "db.history": (params) => {
      const d = db.get(p<{ id: string }>(params).id);
      return { versions: [{ change_set: 1, at: d.updated, origin: ctx.appId, kind: "create" }] };
    },
    "db.at": (params) => ({ data: db.get(p<{ id: string }>(params).id).data }),
    "db.pin": () => null,
    "db.links": () => ({ outgoing: [], incoming: [] }),
    "db.missing_blobs": () => ({ missing: [] }),
    "db.search": (params) => {
      const s = p<{ text: string; type?: string; limit?: number; fields?: string[] }>(params);
      return { docs: db.search(s.text, s.type, s.limit).map((d) => hitOf(d, "body", s.fields)) };
    },
    "db.find": (params) => {
      const s = p<{ text: string; types?: string[]; limit?: number; fields?: string[] }>(params);
      const docs = db.search(s.text, undefined, s.limit ?? 20).filter((d) => !s.types || s.types.includes(d.type));
      return {
        hits: docs.map((d) => hitOf(d, "title", s.fields)),
      };
    },
    "db.types": () => ({ types: db.types() }),
    "db.schemas": async () => ({ schemas: await (await fetch("/__schemas.json")).json() }),

    // Session and permissions: an app with everything it asked for.
    "session.info": () => ({ user: "web", host: "web-host", started: Date.now(), apps: [] }),
    // Nothing to open a document in here: it answers as if the app asked for (or none) did.
    "session.open": (params) => ({ app: p<{ app?: string }>(params).app ?? "" }),
    "session.open_url": (params) => {
      const url = p<{ url?: string }>(params).url;
      if (url && /^https?:/.test(url)) window.open(url, "_blank", "noopener");
      return null;
    },
    "session.launch": () => null,
    "perm.grants": () => ({ grants: [], version: 1 }),
    "perm.request": () => ({ granted: true }),

    // Spelling (spelld): every word is right.
    "spell.languages": () => ({ languages: ["en-US"] }),
    "spell.check": (p) => ({ misspellings: (p as { texts: string[] }).texts.map(() => []) }),
    "spell.suggest": () => ({ suggestions: [] }),
    "spell.words": () => ({ words: [] }),
    "spell.learn": () => null,
    "spell.forget": () => null,
    // Wakeups (schedd): none set.
    "sched.list": () => ({ wakeups: [] }),
    "sched.set": () => null,
    "sched.cancel": () => null,

    // Sounds: silent.
    "synth.play": () => null,
    "synth.stop": () => null,
    "audio.play": () => null,
    "audio.stop": () => null,
  };
  const streams: Record<string, Stream> = {
    "compositor.open_window": (params, part, end) => {
      const w = new Win(p<OpenParams>(params), part, db, ctx.desktop);
      if (!document.title || document.title === "Moxon web host") document.title = `${ctx.appName} · web host`;
      void end;
      return () => w.close();
    },
    // Streams that stay open and say nothing here: no document is opened in
    // the app from elsewhere, no wakeup comes due, and nothing plays.
    "session.opens": () => () => {},
    "audio.watch": () => () => {},
    "sched.wakeups": () => () => {},
    "db.watch": (params, part, end) => {
      try {
        return db.watch(params as Query, part);
      } catch (e) {
        end(e instanceof BusError ? e : new BusError("bad_request", String(e)));
        return () => {};
      }
    },
  };
  return { requests, streams };
}
