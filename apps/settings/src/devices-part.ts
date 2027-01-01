// The Keyboard section's devices: each keyboard's own keymap, and macro pads,
// whose buttons are set by pressing them.

import {
  button,
  db,
  each,
  effect,
  hstack,
  label,
  select,
  signal,
  stream,
  textField,
  toggle,
  untrack,
  vstack,
  type DeviceEvent,
  type InputDevice,
  type KeymapDescription,
  type UiNode,
} from "moxonkit";
import {
  BASE_LAYER,
  buttonsOf,
  choices,
  DEVICE_PREFIX,
  deviceFrom,
  EVERYWHERE,
  layersOf,
  listed,
  matching,
  stepsOf,
  stepsText,
  withButton,
  withoutLayer,
  type Device,
  type Listed,
  type Pad,
} from "./devices.ts";
import { mergePatch, nameProblem } from "./keymap.ts";
import { live } from "./live.ts";

/** A device's keymap when it has none of its own. */
const SAME = "Same as the rest";
const EVERY_APP = "Every app";
const MOST_FOUND = 8;

const muted = (text: () => string) => label({ text, color: "$muted", size: 13, hidden: () => text() === "" });

export interface KeymapLists {
  /** The profiles' names. */
  names: () => string[];
  described: () => KeymapDescription | null;
  /** The apps there are, by id, and what they're called. */
  apps: () => { id: string; name: string }[];
}

export function devicesPart(shown: () => boolean, window: () => number, lists: KeymapLists): UiNode {
  const settings = live({ type: "Setting", where: { key: { $gte: DEVICE_PREFIX, $lt: DEVICE_PREFIX.replace("/", "0") } } });
  const [connected, setConnected] = signal<readonly InputDevice[]>([]);
  const [chosen, setChosen] = signal<string | null>(null);
  const [layer, setLayer] = signal(BASE_LAYER);
  const [app, setApp] = signal<string | null>(null);
  const [pressed, setPressed] = signal<number | null>(null);
  const [search, setSearch] = signal("");
  const [newLayer, setNewLayer] = signal("");
  const [message, setMessage] = signal("");

  const appName = (id: string) => lists.apps().find((a) => a.id === id)?.name ?? id;
  const doc = (id: string) => settings().find((d) => d.data.key === DEVICE_PREFIX + id);
  const list = () => listed(connected(), settings().map((d) => ({ id: String(d.data.key).slice(DEVICE_PREFIX.length), value: d.data.value })));
  const device = (id: string): Device => deviceFrom(doc(id)?.data.value, connected().find((c) => c.id === id)?.name ?? id);

  const choose = (id: string | null) => {
    setChosen(id);
    setLayer(BASE_LAYER);
    setApp(null);
    setPressed(null);
    setSearch("");
    setMessage("");
  };
  // Which devices there are, and the buttons pressed, while the section shows. The
  // compositor tells of a button rather than do what it's for.
  effect((): void | (() => void) => {
    if (!shown()) return;
    return stream<DeviceEvent>(
      "compositor",
      "watch_devices",
      { window: untrack(window) },
      (event) => {
        if (event.kind === "devices") return void setConnected(event.devices);
        if (untrack(chosen) !== event.device) choose(event.device);
        setSearch("");
        setPressed(event.button);
      },
      (error) => {
        if (error) setMessage(`Couldn't look for keyboards: ${error.message}`);
      },
    );
  });

  const save = (id: string, change: (d: Device) => Device) =>
    untrack(() => {
      const next = change(device(id));
      const saved = doc(id);
      const before = saved?.data.value;
      setMessage("");
      const done = saved
        ? db.update(saved.id, { value: typeof before === "object" && before !== null ? mergePatch(before as Record<string, unknown>, { ...next }) : next })
        : db.put("Setting", { key: DEVICE_PREFIX + id, value: next });
      done.catch((e: unknown) => setMessage(`Couldn't save this: ${e instanceof Error ? e.message : String(e)}`));
    });
  const changePad = (id: string, change: (pad: Pad) => Pad) => save(id, (d) => ({ ...d, pad: change(d.pad ?? {}) }));

  const deviceRow = (d: () => Listed): UiNode =>
    hstack(
      { gap: 10, align: "center" },
      vstack(
        { gap: 1, grow: 1 },
        label({ text: () => d().name }),
        muted(() => [device(d().id).pad ? "Macro pad" : "Keyboard", ...(d().connected ? [] : ["not plugged in"])].join(", ")),
      ),
      select({
        options: () => [SAME, ...lists.names()],
        value: () => device(d().id).profile ?? SAME,
        hidden: () => device(d().id).pad !== undefined,
        onChange: (name) =>
          save(untrack(d).id, ({ profile: _, ...rest }) => (name === SAME ? rest : { ...rest, profile: name })),
      }),
      button({ label: () => (chosen() === d().id ? "Done" : "Set Up…"), onClick: () => choose(untrack(chosen) === untrack(d).id ? null : untrack(d).id) }),
    );

  const id = () => chosen() ?? "";
  const pad = () => (chosen() === null ? undefined : device(id()).pad);
  const context = () => (app() === null ? EVERYWHERE : `app:${app()}`);
  const all = () => choices(lists.described(), pad(), appName);
  const setSteps = (code: string, change: (steps: string[]) => string[]) =>
    untrack(() => {
      const now = stepsOf(pad(), layer(), context(), code);
      changePad(id(), (p) => withButton(p, layer(), context(), code, change(now.own ? now.steps : [])));
    });
  const buttonRow = (code: () => string): UiNode => {
    const does = () => stepsOf(pad(), layer(), context(), code());
    const open = () => String(pressed()) === code();
    return vstack(
      { gap: 6 },
      hstack(
        { gap: 10, align: "center" },
        label({ text: () => `Button ${code()}`, w: 90, weight: () => (open() ? "bold" : "normal") }),
        label({ text: () => stepsText(does().steps, all()), color: () => (does().own ? "$text" : "$muted"), grow: 1 }),
        button({ label: "Clear", hidden: () => !does().own, onClick: () => setSteps(untrack(code), () => []) }),
        button({
          label: () => (open() ? "Done" : "Change…"),
          onClick: () => {
            setSearch("");
            setPressed(untrack(open) ? null : Number(untrack(code)));
          },
        }),
      ),
      vstack(
        { gap: 4, hidden: () => !open(), padding: [0, 0, 8, 90] },
        textField({ search: true, placeholder: "Find what it should do", value: search, onChange: setSearch, w: 260 }),
        each(
          () => (open() ? matching(all(), search(), MOST_FOUND) : []),
          (c) => c.id,
          (c) =>
            hstack(
              { gap: 8, align: "center" },
              label({ text: () => c().label, grow: 1 }),
              button({ label: "Do This", onClick: () => setSteps(untrack(code), () => [untrack(c).id]) }),
              button({ label: "Then This", hidden: () => !does().own, onClick: () => setSteps(untrack(code), (s) => [...s, untrack(c).id]) }),
            ),
          { gap: 4 },
        ),
      ),
    );
  };
  const addLayer = () =>
    untrack(() => {
      const name = newLayer().trim();
      const problem = nameProblem(name, layersOf(pad()));
      if (problem) return void setMessage(problem);
      changePad(id(), (p) => ({ ...p, [name]: {} }));
      setNewLayer("");
      setLayer(name);
    });
  const appNames = () => lists.apps().map((a) => a.name).sort((a, b) => a.localeCompare(b));

  return vstack(
    { gap: 10 },
    label({ text: "Keyboards & Devices", weight: "bold", size: 14 }),
    muted(() => (list().length === 0 ? "No keyboard is plugged in that can be set up by itself." : "")),
    each(list, (d) => d.id, deviceRow, { gap: 8 }),
    vstack(
      { gap: 10, hidden: () => chosen() === null },
      label({ text: () => `Set up ${device(id()).name}`, weight: "bold", size: 13, color: "$muted" }),
      hstack(
        { gap: 10, align: "center" },
        label({ text: "Name", w: 120 }),
        textField({
          value: () => device(id()).name,
          w: 220,
          onSubmit: (name) => {
            if (name.trim() !== "") save(untrack(id), (d) => ({ ...d, name: name.trim() }));
          },
        }),
      ),
      toggle({
        label: "It's a macro pad",
        checked: () => pad() !== undefined,
        onChange: (on) => save(untrack(id), ({ pad: before, ...rest }) => (on ? { ...rest, pad: before ?? { [BASE_LAYER]: {} } } : rest)),
      }),
      muted(() => (pad() ? "Its keys are buttons, and type nothing. Turning this off forgets what they do." : "Turn this on only for a pad: its keys will no longer type.")),
      vstack(
        { gap: 10, hidden: () => pad() === undefined },
        hstack(
          { gap: 10, align: "center" },
          label({ text: "Layer", w: 120 }),
          select({ options: () => layersOf(pad()), value: layer, onChange: setLayer }),
          button({
            label: "Remove",
            hidden: () => layer() === BASE_LAYER,
            onClick: () => {
              const gone = untrack(layer);
              setLayer(BASE_LAYER);
              changePad(untrack(id), (p) => withoutLayer(p, gone));
            },
          }),
          textField({ placeholder: "New layer", value: newLayer, onChange: setNewLayer, onSubmit: addLayer, w: 120 }),
          button({ label: "Add", onClick: addLayer }),
        ),
        hstack(
          { gap: 10, align: "center" },
          label({ text: "In", w: 120 }),
          select({
            options: () => [EVERY_APP, ...appNames()],
            value: () => (app() === null ? EVERY_APP : appName(app()!)),
            onChange: (name) => setApp(untrack(lists.apps).find((a) => a.name === name)?.id ?? null),
          }),
        ),
        muted(() => "Press a button on the pad to set what it does."),
        each(() => buttonsOf(pad(), pressed() ?? undefined), (code) => code, buttonRow, { gap: 6 }),
      ),
    ),
    label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" }),
  );
}
