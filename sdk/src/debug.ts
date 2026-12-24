// Debug names: which of the app's functions made each node, read off the call
// stack, so the layout inspector can say `threadRow` where it would otherwise
// say `hstack #212`; and where the call that made it is (in the app's source
// file, or in its bundle), so an edit made in the inspector can be saved back to
// the source (tools/ui-save.ts).
//
// The SDK's own frames are skipped: each SDK module that makes nodes or calls the
// app back marks where its code starts and ends (`here()` at the top, `sdkCode`
// at the bottom). That works the same when each module is a file of its own (as
// app-host runs apps, and in Node's tests) and in a bundle, where esbuild kept
// each module in one piece.

type Frame = { name: string | null; file: string | null; line: number; col: number };

/** A place in the source: the frame `here()` was called from. */
export type Spot = { file: string; line: number };

const sdk: { file: string; from: number; to: number }[] = [];
const FROM = here();

/** Where the caller is. */
export function here(): Spot {
  const frame = frames(new Error().stack ?? "").find((_, i) => i === 1);
  return { file: frame?.file ?? "", line: frame?.line ?? 0 };
}

/** Mark the lines between two spots in one module as the SDK's. */
export function sdkCode(from: Spot, to: Spot) {
  if (from.file && from.file === to.file) sdk.push({ file: from.file, from: from.line, to: to.line });
}

/** Who made a node: the app function's name, and where the call that made it is. */
export type Origin = { name?: string; at?: string };

/**
 * Where a node being made comes from, read off the stack past the SDK's frames.
 *
 * `at` is the first of the app's frames: the call that made the node (`label(`
 * in `label({ text: "Hi" })`). An app run from its sources (each file a module,
 * named by its path from the repository) gives `FILE:LINE:COL`, such as
 * `apps/music/src/views.ts:12:5`: the place in the TypeScript itself, since
 * app-host blanks the types out without moving anything. A bundle gives
 * `LINE:COL` in the bundle, which its source map leads back to the source; and
 * `LINE` where there's no column.
 *
 * `name` is the first named function: anonymous functions and native ones
 * (`Array.map`) are passed over, so a `.map((x) => label(...))` inside
 * `threadRow` is `threadRow`. If the stack comes back into the SDK first (the
 * anonymous function given to `openWindow`), there's no name.
 */
export function origin(): Origin {
  const stack = new Error().stack ?? "";
  let made = origins.get(stack);
  if (!made) {
    if (origins.size >= MOST_ORIGINS) origins.clear();
    origins.set(stack, (made = originOf(stack)));
  }
  return made;
}

/** What each stack came to: most nodes are made where others were (the rows of a
 * list, say), and reading a stack takes about as long as all the rest of making one. */
const origins = new Map<string, Origin>();
const MOST_ORIGINS = 1000;

/** The origin an Error's `stack` leads to, read past the SDK's frames. */
export function originOf(stack: string): Origin {
  let at: string | undefined;
  for (const f of frames(stack)) {
    const ours = f.file !== null && sdk.some((r) => r.file === f.file && f.line >= r.from && f.line <= r.to);
    if (ours) {
      if (at !== undefined) return { at };
      continue;
    }
    if (f.file === null) continue;
    at ??= `${sourceFile(f.file)}${f.col > 0 ? `${f.line}:${f.col}` : `${f.line}`}`;
    if (f.name) return { name: f.name, at };
  }
  return at === undefined ? {} : { at };
}

/** `FILE:` for a frame in one of the app's own source modules (`apps/x/src/main.ts`),
 * nothing for one in a bundle or a URL (Node's tests). */
function sourceFile(file: string): string {
  return /\.m?ts$/.test(file) && !file.includes(":") && !file.startsWith("/") ? `${file}:` : "";
}

/**
 * The frames of an Error's stack, innermost first, in QuickJS's form
 * (`at name (file:line:col)`, `at <anonymous> (...)`, `at map (native)`) or V8's
 * (`at Object.name (file:line:col)`, `at file:line:col`, `at Array.map (<anonymous>)`).
 */
export function frames(stack: string): Frame[] {
  const out: Frame[] = [];
  for (const text of stack.split("\n")) {
    const m = /^\s*at (?:async )?(?:(.*?) \((.*)\)|(.*))$/.exec(text);
    if (!m) continue;
    const where = m[2] ?? m[3] ?? "";
    const place = /^(.*):(\d+):(\d+)$/.exec(where) ?? /^(.*):(\d+)$/.exec(where);
    const name = m[1] === undefined ? null : functionName(m[1]);
    out.push(
      place
        ? { name, file: place[1], line: Number(place[2]), col: Number(place[3] ?? 0) }
        : { name, file: null, line: 0, col: 0 },
    );
  }
  return out;
}

/** `threadRow` from `threadRow`, `Object.threadRow`, `new Row` or `Object.f [as g]`; null if anonymous. */
function functionName(text: string): string | null {
  const bare = text.replace(/^new /, "").replace(/ \[as [^\]]*\]$/, "");
  const name = bare.slice(bare.lastIndexOf(".") + 1);
  return name === "" || name === "<anonymous>" ? null : name;
}

sdkCode(FROM, here());
