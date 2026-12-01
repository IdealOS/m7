// Debug names: which of the app's functions made each node, read off the call
// stack, so the layout inspector can say `threadRow` where it would otherwise
// say `hstack #212`.
//
// The SDK's own frames are skipped: each SDK module that makes nodes or calls the
// app back marks where its code starts and ends (`here()` at the top, `sdkCode`
// at the bottom). That works the same in a bundle, where esbuild keeps each module
// in one piece, and in Node's tests, where each module is a file of its own.

type Frame = { name: string | null; file: string | null; line: number };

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

/**
 * The name of the app's function that's making a node: the first named function
 * past the SDK's frames. Anonymous functions and native ones (`Array.map`) are
 * passed over, so a `.map((x) => label(...))` inside `threadRow` is `threadRow`.
 * If the stack comes back into the SDK first (the anonymous function given to
 * `openWindow`), there's no name.
 */
export function madeBy(): string | undefined {
  let left = false;
  for (const f of frames(new Error().stack ?? "")) {
    const ours = f.file !== null && sdk.some((r) => r.file === f.file && f.line >= r.from && f.line <= r.to);
    if (ours) {
      if (left) return undefined;
      continue;
    }
    if (f.file === null) continue;
    left = true;
    if (f.name) return f.name;
  }
  return undefined;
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
    const place = /^(.*):(\d+):\d+$/.exec(where) ?? /^(.*):(\d+)$/.exec(where);
    const name = m[1] === undefined ? null : functionName(m[1]);
    out.push(place ? { name, file: place[1], line: Number(place[2]) } : { name, file: null, line: 0 });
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
