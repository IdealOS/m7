// The device's news feeds as the window shows them, and what's marked or subscribed to
// on its way to the database. What a feed is, and how a list reads and is searched, is
// the Feeds app's (apps/feeds/src/feeds.ts).

import { useCallback, useEffect, useRef, useState } from "react";
import { feedOf, itemOf } from "../../../apps/feeds/src/feeds.ts";
import type { Feed, Item } from "../../../apps/feeds/src/feeds.ts";
import type { Backend, Marks } from "./backend.ts";
import { readArticle } from "./article.ts";
import type { Part } from "./article.ts";
import { errorText } from "./hooks.ts";

/** The article of the item that's open. */
export interface Article {
  /** Its item. */
  id: string;
  /** What it says; null while it loads, and empty if the feed gave none. */
  parts: readonly Part[] | null;
}

export interface FeedStore {
  loaded: boolean;
  feeds: readonly Feed[];
  /** The items of `feeds`, the newest first. */
  items: readonly Item[];
  unread: number;
  article: Article | null;
  error: string | null;
  clearError(): void;
  /** Open an item, which marks it read; null for none. */
  open(id: string | null): void;
  mark(ids: readonly string[], marks: Marks): void;
  /** Resolves to the new feed's id, or null if it couldn't be made. */
  subscribe(url: string): Promise<string | null>;
  unsubscribe(id: string): void;
}

export function useFeeds(backend: Backend): FeedStore {
  const [docs, setDocs] = useState<{ feeds: Feed[]; items: Item[] } | null>(null);
  const [article, setArticle] = useState<Article | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Calls go one at a time, in order: a list asked for before an item was marked would
  // otherwise come after, and have it unread again.
  const last = useRef<Promise<unknown>>(Promise.resolve());
  const inTurn = useCallback(<T>(f: () => Promise<T>): Promise<T | null> => {
    const mine = last.current.then(f).catch((e: unknown) => {
      setError(errorText(e));
      return null;
    });
    last.current = mine;
    return mine;
  }, []);
  /** Marks shown already that the database doesn't have yet, by how many calls are to come. */
  const waiting = useRef(0);
  const load = useCallback(async () => {
    const got = await backend.feeds();
    if (waiting.current > 0) return;
    const feeds = got.feeds.map(feedOf);
    const have = new Set(feeds.map((f) => f.id));
    // The device takes a while to delete the items of a feed that's gone.
    setDocs({ feeds, items: got.items.map(itemOf).filter((i) => have.has(i.feed)) });
  }, [backend]);
  useEffect(() => {
    let live = true;
    const reload = () => void inTurn(async () => live && (await load()));
    reload();
    const stop = backend.onDocsChanged(reload);
    return () => {
      live = false;
      stop();
    };
  }, [backend, inTurn, load]);

  /** Change what's shown at once, and then the database. */
  const change = async (f: () => Promise<unknown>) => {
    waiting.current++;
    await inTurn(f);
    waiting.current--;
    // What sync brought meanwhile, or how things are after all if it failed.
    await inTurn(load);
  };
  const mark = (ids: readonly string[], marks: Marks) => {
    const which = new Set(ids);
    setDocs((d) => d && { ...d, items: d.items.map((i) => (which.has(i.id) ? { ...i, ...marks } : i)) });
    void change(() => backend.markItems(ids, marks));
  };
  const opened = useRef<string | null>(null);
  const open = (id: string | null) => {
    opened.current = id;
    setArticle(id === null ? null : { id, parts: null });
    if (id === null) return;
    // Not in turn: an article doesn't wait for a long list.
    backend.article(id).then(
      (tree) => opened.current === id && setArticle({ id, parts: readArticle(tree) }),
      (e: unknown) => opened.current === id && setError(errorText(e)),
    );
    if (docs?.items.some((i) => i.id === id && !i.read)) mark([id], { read: true });
  };
  return {
    loaded: docs !== null,
    feeds: docs?.feeds ?? [],
    items: docs?.items ?? [],
    unread: docs?.items.filter((i) => !i.read).length ?? 0,
    article,
    error,
    clearError: () => setError(null),
    open,
    mark,
    subscribe: async (url) => {
      const made = await inTurn(async () => {
        const doc = await backend.subscribe(url);
        await load();
        return doc.id;
      });
      return made;
    },
    unsubscribe: (id) => {
      setDocs((d) => d && { feeds: d.feeds.filter((f) => f.id !== id), items: d.items.filter((i) => i.feed !== id) });
      void change(() => backend.unsubscribe(id));
    },
  };
}
