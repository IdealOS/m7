// The pictures on the timeline's posts, fetched a few at a time by sociald and
// named here by the blobs it keeps them in. They're forgotten with the app.

/** How many are asked for at once. */
const AT_ONCE = 4;

export interface Thumbs {
  /** The blob of the picture at `url`: "" while it's coming, null if it can't be had. */
  blob: (url: string) => string | null;
  /** Fetch those of `urls` not fetched yet, in order. */
  want: (urls: readonly string[]) => void;
  /** The blob for `url` couldn't be drawn: sociald keeps one only for a day, so
   * it's fetched again, once. */
  lost: (url: string) => void;
}

/** `fetch` gives a picture's blob; `got` is where the blobs found are kept, a signal. */
export function thumbs(
  fetch: (url: string) => Promise<string>,
  [got, setGot]: readonly [() => Readonly<Record<string, string | null>>, (next: (now: Readonly<Record<string, string | null>>) => Readonly<Record<string, string | null>>) => void],
): Thumbs {
  const asked = new Set<string>();
  const again = new Set<string>();
  const waiting: string[] = [];
  let coming = 0;

  const put = (url: string, blob: string | null) => setGot((now) => ({ ...now, [url]: blob }));
  const next = () => {
    while (coming < AT_ONCE && waiting.length > 0) {
      const url = waiting.shift()!;
      coming++;
      void fetch(url)
        .then(
          (blob) => put(url, blob),
          () => {
            put(url, null);
            // Refresh asks again.
            asked.delete(url);
          },
        )
        .then(() => {
          coming--;
          next();
        });
    }
  };
  const want = (urls: readonly string[]) => {
    for (const url of urls) {
      if (url === "" || asked.has(url)) continue;
      asked.add(url);
      waiting.push(url);
    }
    next();
  };
  return {
    blob: (url) => (url === "" ? null : (got()[url] === undefined ? "" : got()[url]!)),
    want,
    lost: (url) => {
      if (again.has(url)) return put(url, null);
      again.add(url);
      asked.delete(url);
      put(url, "");
      want([url]);
    },
  };
}
