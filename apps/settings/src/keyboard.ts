// The Keyboard section's keymaps: which one is in use, which keys Mod and Sys
// are, which modifiers ask what of a drag or a click, and every action with its
// keys, to change by pressing others.

import {
  button,
  db,
  each,
  effect,
  hstack,
  label,
  request,
  select,
  signal,
  textControl,
  textField,
  untrack,
  vstack,
  type CapturedChord,
  type KeymapAction,
  type KeymapDescription,
  type UiNode,
} from "moxonkit";
import { devicesPart } from "./devices-part.ts";
import {
  addKeys,
  changed,
  CHOSEN_KEY,
  clashes,
  clashText,
  DEFAULT_PROFILE,
  freeName,
  keyOf,
  mergePatch,
  modifierChoices,
  modifierLabel,
  modifierNamed,
  nameProblem,
  originText,
  placeText,
  pointerChoices,
  pointerKey,
  pointerLabel,
  pointerNamed,
  PROFILE_PREFIX,
  profileFrom,
  putBack,
  removeKeys,
  rows,
  withMod,
  withPointer,
  type PointerName,
  type Profile,
  type Row,
} from "./keymap.ts";
import { live } from "./live.ts";

/** How long to wait for keys to be pressed, before giving up. */
const CAPTURE_MS = 5 * 60_000;
const NAME_W = 165;

/** A chord the user pressed for an action, that's something else's. */
interface Taking {
  action: KeymapAction;
  chord: string;
  text: string;
}

const muted = (text: () => string) => label({ text, color: "$muted", size: 13, hidden: () => text() === "" });

/** The field that searches the shortcuts, to focus from code. */
export const shortcutSearch = textControl();

/** The keymap part of the section. `window` is Settings' window, whose keys are heard. */
export function keymapPart(shown: () => boolean, window: () => number): UiNode {
  const settings = live({
    type: "Setting",
    where: { $or: [{ key: CHOSEN_KEY }, { key: { $gte: PROFILE_PREFIX, $lt: PROFILE_PREFIX.replace("/", "0") } }] },
  });
  const apps = live({ type: "App", fields: ["id", "name"], limit: 1000 });
  const appName = (id: string) => {
    const name = apps().find((a) => a.data.id === id)?.data.name;
    return typeof name === "string" ? name : id;
  };
  const doc = (key: string) => settings().find((d) => d.data.key === key);
  const [described, setDescribed] = signal<KeymapDescription | null>(null);
  const [search, setSearch] = signal("");
  const [waiting, setWaiting] = signal<string | null>(null);
  const [taking, setTaking] = signal<Taking | null>(null);
  const [message, setMessage] = signal("");
  const [deleting, setDeleting] = signal(false);

  const shipped = () => described()?.shipped ?? [DEFAULT_PROFILE];
  const own = () =>
    settings()
      .map((d) => String(d.data.key))
      .filter((k) => k.startsWith(PROFILE_PREFIX))
      .map((k) => k.slice(PROFILE_PREFIX.length))
      .filter((n) => !shipped().includes(n))
      .sort((a, b) => a.localeCompare(b));
  const names = () => [...new Set([...shipped(), ...own()])];
  /** The profile in use: the first if the one chosen is gone. */
  const current = () => {
    const name = doc(CHOSEN_KEY)?.data.value;
    return typeof name === "string" && names().includes(name) ? name : DEFAULT_PROFILE;
  };
  const isShipped = () => shipped().includes(current());
  const stored = (name: string) => doc(PROFILE_PREFIX + name)?.data.value;

  // What the profile comes to, asked for again as it changes. An answer that comes
  // after a later question is dropped.
  let asked = 0;
  const describe = (name: string, value: unknown) => {
    const mine = ++asked;
    request<KeymapDescription>("compositor", "describe_keymap", { name, ...(value === undefined ? {} : { value }) }).then(
      (d) => {
        if (mine === asked) setDescribed(d);
      },
      (e: unknown) => setMessage(`Couldn't list the keys: ${e instanceof Error ? e.message : String(e)}`),
    );
  };
  effect(() => {
    if (!shown()) return;
    // Not `current`, which follows the answer, so this would ask again for ever.
    // A profile that's gone comes to the same as the first.
    const chosen = doc(CHOSEN_KEY)?.data.value;
    const name = typeof chosen === "string" ? chosen : DEFAULT_PROFILE;
    const value = stored(name);
    untrack(() => describe(name, value));
  });

  const attempt = async (what: () => Promise<unknown>) => {
    setMessage("");
    try {
      await what();
    } catch (e) {
      setMessage(`Couldn't save this: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  const choose = async (name: string) => {
    const chosen = untrack(() => doc(CHOSEN_KEY));
    if (chosen) await db.update(chosen.id, { value: name });
    else await db.put("Setting", { key: CHOSEN_KEY, value: name });
  };
  /** Make a profile of the one in use as `change` has it, and use it. */
  const copy = async (name: string, value: Profile) => {
    await db.put("Setting", { key: PROFILE_PREFIX + name, value });
    await choose(name);
  };
  /** Change the profile in use. The shipped ones stay as they came: changing one
   * makes a copy. */
  const change = (by: (profile: Profile, all: KeymapDescription) => Profile) =>
    untrack(() => {
      const all = described();
      if (!all) return;
      const name = current();
      const before = stored(name);
      const next = by(profileFrom(isShipped() ? undefined : before, all), all);
      void attempt(async () => {
        const saved = untrack(() => doc(PROFILE_PREFIX + name));
        if (untrack(isShipped) || !saved) return copy(freeName("My Keys", untrack(names)), next);
        const from = typeof before === "object" && before !== null ? (before as Record<string, unknown>) : {};
        await db.update(saved.id, { value: mergePatch(from, { ...next }) });
      });
    });

  const capture = async (action: KeymapAction) => {
    const key = keyOf(action);
    setTaking(null);
    setWaiting(key);
    let chord: string | null | undefined;
    try {
      chord = (await request<CapturedChord>("compositor", "capture_chord", { window: window() }, { timeoutMs: CAPTURE_MS })).chord;
    } catch {
      // Nothing was pressed in all that time.
    }
    // Another action may be waiting by now.
    if (untrack(waiting) === key) setWaiting(null);
    const all = untrack(described);
    const now = all?.actions.find((a) => keyOf(a) === key);
    if (!chord || !all || !now) return;
    const found = clashes(all, now, chord);
    if (found.length > 0) return void setTaking({ action: now, chord, text: clashText(now, found, untrack(() => appName)) });
    const pressed = chord;
    change((p, d) => addKeys(p, d, now, pressed));
  };
  const take = () => {
    const t = untrack(taking);
    setTaking(null);
    if (t) change((p, d) => addKeys(p, d, t.action, t.chord));
  };

  const actionRow = (a: () => KeymapAction): UiNode => {
    const key = () => keyOf(a());
    const waits = () => waiting() === key();
    const asks = () => taking() !== null && keyOf(taking()!.action) === key();
    return vstack(
      { gap: 4 },
      hstack(
        { gap: 8, align: "center" },
        vstack({ gap: 1, w: NAME_W }, label({ text: () => a().label }), muted(() => originText(a()))),
        each(
          () => a().keys,
          (k) => `${k.context} ${k.chord}`,
          (k) =>
            hstack(
              { gap: 6, align: "center" },
              label({ text: () => `${k().label}${placeText(k())}`, w: 172 }),
              button({ icon: "x", onClick: () => change((p, d) => removeKeys(p, d, untrack(k))) }),
            ),
          { gap: 2, grow: 1 },
        ),
        button({ label: "Put Back", hidden: () => !changed(a()), onClick: () => change((p, d) => putBack(p, d, untrack(a))) }),
        button({ label: () => (waits() ? "Press Keys…" : "Add Keys"), onClick: () => void capture(untrack(a)) }),
      ),
      hstack(
        { gap: 8, align: "center", hidden: () => !asks() },
        label({ text: () => (asks() ? taking()!.text : ""), color: "$danger", size: 13, grow: 1 }),
        button({ label: "Replace", onClick: take }),
        button({ label: "Cancel", onClick: () => setTaking(null) }),
      ),
    );
  };
  const list = () => (shown() ? rows(described(), search(), appName) : []);
  const modifier = (text: string, value: () => string, choices: () => string[], set: (key: string) => void, about: string) =>
    hstack(
      { gap: 10, align: "center" },
      label({ text, w: 120 }),
      select({
        options: choices,
        value: () => modifierLabel(value()),
        onChange: (l) => {
          const key = modifierNamed(l);
          if (key) set(key);
        },
      }),
      muted(() => about),
    );
  const modKeys = () => described() ?? { mod_key: "command", sys_key: "ctrl" };
  /** What the profile in use says of the pointer. The shipped ones say nothing. */
  const pointer = () => profileFrom(isShipped() ? undefined : stored(current()), modKeys()).pointer;
  const pointerModifier = (text: string, name: PointerName, about: string) =>
    hstack(
      { gap: 10, align: "center" },
      label({ text, w: 120 }),
      select({
        options: () => pointerChoices(modKeys()),
        value: () => pointerLabel(pointerKey(pointer(), name), modKeys()),
        onChange: (l) => {
          const key = pointerNamed(l, untrack(modKeys));
          if (key !== undefined) change((p) => withPointer(p, name, key));
        },
      }),
      muted(() => about),
    );
  const rename = (name: string) => {
    const old = untrack(current);
    const to = name.trim();
    const problem = to === old ? null : nameProblem(to, untrack(names));
    if (problem) return void setMessage(problem);
    const saved = untrack(() => doc(PROFILE_PREFIX + old));
    if (to === old || !saved) return;
    void attempt(async () => {
      await db.update(saved.id, { key: PROFILE_PREFIX + to });
      await choose(to);
    });
  };
  const remove = () => {
    setDeleting(false);
    const saved = untrack(() => doc(PROFILE_PREFIX + current()));
    if (!saved || untrack(isShipped)) return;
    void attempt(async () => {
      await choose(DEFAULT_PROFILE);
      await db.remove(saved.id);
    });
  };

  const appList = () =>
    apps().flatMap((a) => (typeof a.data.id === "string" ? [{ id: a.data.id, name: appName(a.data.id) }] : []));
  return vstack(
    { gap: 10 },
    devicesPart(shown, window, { names, described, apps: appList }),
    label({ text: "Shortcuts", weight: "bold", size: 14 }),
    hstack(
      { gap: 10, align: "center" },
      label({ text: "Keymap", w: 120 }),
      select({ options: names, value: current, onChange: (name) => void attempt(() => choose(name)) }),
      button({
        label: "Duplicate",
        onClick: () => {
          const all = untrack(described);
          const name = untrack(current);
          if (!all) return;
          const value = profileFrom(untrack(isShipped) ? undefined : untrack(() => stored(name)), all);
          void attempt(() => copy(freeName(`${name} copy`.slice(0, 36), untrack(names)), value));
        },
      }),
      button({ label: "Delete…", hidden: () => isShipped() || deleting(), onClick: () => setDeleting(true) }),
    ),
    hstack(
      { gap: 8, align: "center", hidden: () => isShipped() || !deleting() },
      label({ text: () => `Delete “${current()}” and the keys you set in it?`, grow: 1 }),
      button({ label: "Delete", onClick: remove }),
      button({ label: "Cancel", onClick: () => setDeleting(false) }),
    ),
    hstack(
      { gap: 10, align: "center", hidden: isShipped },
      label({ text: "Name", w: 120 }),
      textField({ value: current, w: 220, onSubmit: rename }),
      muted(() => "Press Return to rename it."),
    ),
    muted(() => (isShipped() ? `“${current()}” stays as it came. Changing a key here makes a copy for you to keep.` : "")),
    modifier(
      "Main modifier",
      () => described()?.mod_key ?? "command",
      () => modifierChoices(),
      (key) => change((p) => withMod(p, key)),
      "For shortcuts such as Copy and New.",
    ),
    modifier(
      "System modifier",
      () => described()?.sys_key ?? "ctrl",
      () => modifierChoices(described()?.mod_key),
      (key) => change((p) => ({ ...p, sys_key: key })),
      "For windows and workspaces.",
    ),
    hstack({ padding: [8, 0, 0, 0] }, label({ text: "While Dragging and Clicking", weight: "bold", size: 13, color: "$muted" })),
    pointerModifier("Keep straight", "constrain", "In one direction, or in proportion."),
    pointerModifier("Add to selection", "add-to-selection", "Clicks add to it, or take away."),
    pointerModifier("Drag a copy", "duplicate", "Leaves the original where it was."),
    label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" }),
    hstack({ padding: [8, 0, 0, 0] }, textField({ search: true, control: shortcutSearch, placeholder: "Find an action or keys", value: search, onChange: setSearch, w: 260 })),
    muted(() => (waiting() === null ? "" : "Press the keys, or Escape to stop.")),
    each(
      list,
      (r: Row) => (r.kind === "heading" ? `# ${r.text}` : keyOf(r.action)),
      (r) => {
        const first = untrack(r);
        if (first.kind === "heading") return vstack({ padding: [8, 0, 0, 0] }, label({ text: first.text, weight: "bold", size: 13, color: "$muted" }));
        let last = first.action;
        return actionRow(() => {
          const now = r();
          return now.kind === "action" ? (last = now.action) : last;
        });
      },
      { gap: 6 },
    ),
  );
}
