// Which call in an app's TypeScript made a node: just enough reading of the
// language to find it from the node's `debug_src`. tools/ui-save.ts and
// tools/ui-source.ts use it on the repository's files, and the Inspector on the
// files an app was installed with, so nothing here may need Node.

// --- Reading just enough TypeScript ------------------------------------------------

/** The index just past the string, template or comment starting at `i`, or `i` if none does. */
export function skipToken(t: string, i: number): number {
  const c = t[i];
  if (c === '"' || c === "'") {
    for (let j = i + 1; j < t.length; j++) {
      if (t[j] === "\\") j++;
      else if (t[j] === c) return j + 1;
      else if (t[j] === "\n") break;
    }
    throw new Error("a string doesn't end");
  }
  if (c === "`") {
    for (let j = i + 1; j < t.length; j++) {
      if (t[j] === "\\") j++;
      else if (t[j] === "`") return j + 1;
      else if (t[j] === "$" && t[j + 1] === "{") j = closing(t, j + 1);
    }
    throw new Error("a template doesn't end");
  }
  if (c === "/" && t[i + 1] === "/") {
    const end = t.indexOf("\n", i);
    return end < 0 ? t.length : end;
  }
  if (c === "/" && t[i + 1] === "*") {
    const end = t.indexOf("*/", i + 2);
    if (end < 0) throw new Error("a comment doesn't end");
    return end + 2;
  }
  return i;
}

/** The index of the bracket that closes the one at `open`. */
export function closing(t: string, open: number): number {
  let depth = 0;
  for (let i = open; i < t.length; ) {
    const past = skipToken(t, i);
    if (past !== i) {
      i = past;
      continue;
    }
    const c = t[i];
    if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") {
      depth--;
      if (depth === 0) return i;
    }
    i++;
  }
  throw new Error("a bracket isn't closed");
}

/** Past whitespace and comments from `i`. */
export function skipSpace(t: string, i: number): number {
  for (;;) {
    while (i < t.length && /\s/.test(t[i])) i++;
    const past = t[i] === "/" ? skipToken(t, i) : i;
    if (past === i) return i;
    i = past;
  }
}

/** The `>` closing the type arguments whose `<` is at `open`. */
export function closingAngle(t: string, open: number): number {
  let depth = 0;
  for (let i = open; i < t.length; i++) {
    if (t[i] === "<") depth++;
    else if (t[i] === ">" && --depth === 0) return i;
  }
  return open;
}

/** The offset of 1-based line `line`, column `col` in `t`. */
export function offsetOf(t: string, line: number, col: number): number {
  let at = 0;
  for (let l = 1; l < line; l++) {
    const nl = t.indexOf("\n", at);
    if (nl < 0) throw new Error(`there's no line ${line}`);
    at = nl + 1;
  }
  return at + col - 1;
}

/** 1-based line of offset `i` in `t`. */
export function lineOf(t: string, i: number): number {
  let n = 1;
  for (let j = t.indexOf("\n"); j >= 0 && j < i; j = t.indexOf("\n", j + 1)) n++;
  return n;
}

// --- Which call made a node --------------------------------------------------------
//
// QuickJS doesn't say where a call starts: a frame's column is the last place it
// marked before the call, which for `hstack({ gap: 4 }, label(...), button(...))`
// is the last argument, `button(`. So a stack and the last thing made in its
// arguments come with the same `debug_src`, and the call there is the innermost
// one. Which call made a node is told by its type: from that place, out through
// the calls around it, the first `hstack(` (the node's kind, as `textField` is
// `text_field`). Stacks inside stacks share it too, so each is looked for past
// the call of the one in it: `chain` lists the kinds from the innermost out.

/** Node kinds whose SDK function isn't named for them. */
const BUILDERS: Record<string, string[]> = { vlist: ["virtualList", "table"] };

/** Whether a call to `name` makes a node of kind `kind`. */
function makes(name: string, kind: string): boolean {
  const norm = (s: string) => s.toLowerCase().replace(/_/g, "");
  return norm(name) === norm(kind) || (BUILDERS[kind]?.includes(name) ?? false);
}

/** A call in the source: where its callee starts, its name (the last part of `ui.hstack`), and its `(`. */
interface Call {
  start: number;
  name: string;
  open: number;
}

/** The call whose callee starts at `i`, if one does. */
function callAt(t: string, i: number): Call | undefined {
  const callee = /^[A-Za-z_$][\w$.]*/.exec(t.slice(i, i + 200));
  if (!callee) return undefined;
  let open = skipSpace(t, i + callee[0].length);
  if (t[open] === "<") open = skipSpace(t, closingAngle(t, open) + 1);
  if (t[open] !== "(") return undefined;
  return { start: i, name: callee[0].slice(callee[0].lastIndexOf(".") + 1), open };
}

/** The calls whose parentheses are open at `at`, innermost first. */
function callsAround(t: string, at: number): Call[] {
  const open: (Call | null)[] = [];
  for (let i = 0; i < at; ) {
    const past = skipToken(t, i);
    if (past !== i) {
      i = past;
      continue;
    }
    const c = t[i];
    if (c === "(") open.push(calleeBefore(t, i));
    else if (c === "[" || c === "{") open.push(null);
    else if (c === ")" || c === "]" || c === "}") open.pop();
    i++;
  }
  return open.filter((c): c is Call => c !== null).reverse();
}

/** The call whose `(` is at `paren`, by the name before it; null for a `(` that isn't a call's. */
function calleeBefore(t: string, paren: number): Call | null {
  let j = paren - 1;
  while (j >= 0 && /\s/.test(t[j])) j--;
  if (t[j] === ">") {
    // Type arguments: back to their `<`.
    for (let depth = 0; j >= 0; j--) {
      if (t[j] === ">") depth++;
      else if (t[j] === "<" && --depth === 0) break;
    }
    j--;
    while (j >= 0 && /\s/.test(t[j])) j--;
  }
  const end = j + 1;
  while (j >= 0 && /[\w$.?]/.test(t[j])) j--;
  const callee = t.slice(j + 1, end).replace(/^[.?]+/, "");
  if (!/^[A-Za-z_$]/.test(callee)) return null;
  return { start: end - callee.length, name: callee.slice(callee.lastIndexOf(".") + 1), open: paren };
}

/**
 * The offset of the call that made a node, from the place its `debug_src` leads
 * to (`at`) and the kinds of the nodes there, innermost first, ending with its
 * own. A kind with no call to match (the SDK's `listStatus` makes an hstack) is
 * passed over, leaving the call found so far.
 */
export function findCall(t: string, at: number, chain: string[]): number {
  const around = callsAround(t, at);
  const here = callAt(t, at);
  let found: Call | undefined;
  for (const kind of chain) {
    const candidates = found === undefined ? [...(here ? [here] : []), ...around] : around.filter((c) => c.open < found!.start);
    found = candidates.find((c) => makes(c.name, kind)) ?? found;
  }
  return found?.start ?? at;
}

/**
 * Where the call that made a node is, 1-based: `line`:`col` is where its
 * `debug_src` leads, and `chain` the kinds of the nodes there (see `findCall`).
 * In text the scanner can't read, or without that line, the place as given.
 */
export function madeAt(t: string, line: number, col: number, chain: string[]): { line: number; col: number } {
  if (chain.length === 0) return { line, col };
  try {
    const at = findCall(t, offsetOf(t, line, col), chain);
    return { line: lineOf(t, at), col: at - (at === 0 ? -1 : t.lastIndexOf("\n", at - 1)) };
  } catch {
    return { line, col };
  }
}

// --- The kinds of the nodes made at one place ---------------------------------------

/** What inspect_tree says of a node, as much as `chainOf` needs. */
export interface MadeNode {
  type: string;
  props: Record<string, unknown>;
  children?: MadeNode[];
}

/**
 * The kinds of the nodes whose calls share `n`'s place, innermost first, ending
 * with `n`'s own: a child made at the same place was made in `n`'s arguments.
 */
export function chainOf(n: MadeNode): string[] {
  const src = n.props.debug_src;
  const inner = src === undefined ? undefined : n.children?.find((c) => c.props.debug_src === src);
  return inner ? [...chainOf(inner), n.type] : [n.type];
}
