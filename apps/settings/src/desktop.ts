// The Desktop section: what the desktop shows behind the windows. A preview at
// the top, a menu of kinds, each kind's choices below it, and how much grain goes
// over it. Every change is saved to the `desktop.background` setting (grain to
// `desktop.grain`) as it's made, and the compositor shows it at
// once (sliders are saved a moment after they stop, not at every step).

import {
  button,
  colorPicker,
  cssToHex,
  db,
  dialog,
  each,
  effect,
  hstack,
  image,
  installedPalettes,
  label,
  onCleanup,
  rect,
  select,
  signal,
  slider,
  textField,
  toggle,
  untrack,
  vstack,
  type ColorPicker,
  type UiNode,
} from "@idealos/sdk";
import {
  BACKGROUND_KEY,
  DENSITIES,
  GRAIN_KEY,
  FITS,
  GLOBE_MAPS_KEY,
  GRADIENT_PRESETS,
  KINDS,
  SHAPES,
  MAX_COLORS,
  PALETTES,
  SPEEDS,
  SWATCHES,
  addStop,
  applyPreset,
  backgroundOf,
  globeMapsOf,
  grainOf,
  isColor,
  moveStop,
  photoOf,
  presetOf,
  previewOf,
  rowsOf,
  savedAs,
  recolor,
  removeStop,
  switchKind,
  takesGrain,
  type Background,
  type GradientValue,
  type Kind,
  type Photo,
} from "./background.ts";
import { PIE_MENU_KEY } from "./display.ts";

/** How long after the last change a slider's value is saved. */
const SAVE_AFTER_MS = 150;
/** How many of the newest photos the picker offers, in rows of how many. */
const PHOTOS = 45;
const PHOTO_COLUMNS = 5;
/** The ready-made gradients, in rows of how many. */
const PRESET_COLUMNS = 4;

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

function muted(text: string | (() => string)): UiNode {
  return label({ text, color: "$muted", size: 13 });
}

/** A label and its value's control, side by side. */
function row(name: string, ...controls: UiNode[]): UiNode {
  return hstack({ gap: 10, align: "center" }, label({ text: name, w: 110 }), ...controls);
}

/** Pick `values` by label in a select. */
function choose<T extends string>(
  values: readonly { value: T; label: string }[],
  value: () => T,
  onChange: (v: T) => void,
): UiNode {
  return select({
    options: values.map((v) => v.label),
    value: () => values.find((v) => v.value === value())?.label ?? values[0]!.label,
    onChange: (l) => {
      const v = values.find((x) => x.label === l);
      if (v) onChange(v.value);
    },
  });
}

/**
 * A colour: its swatch, which opens the colour picker on it, and its hex text
 * (saved once it's a colour). Any other way CSS writes one comes to its hex: a
 * function once it's closed, the rest (a name, `#f60`) at Enter, as more may follow.
 */
function colorField(picker: ColorPicker, value: () => string, onChange: (c: string) => void): UiNode {
  return hstack(
    { gap: 8, align: "center" },
    button({ label: "", color: value, w: 28, h: 28, onClick: () => picker.open(value(), onChange) }),
    textField({
      w: 110,
      value,
      placeholder: "#rrggbb",
      onChange: (s) => {
        const c = isColor(s.trim()) || s.trim().endsWith(")") ? cssToHex(s) : null;
        if (c) onChange(c);
      },
      onSubmit: (s) => {
        const c = cssToHex(s);
        if (c) onChange(c);
      },
    }),
  );
}

export function desktopSection(shown: () => boolean): UiNode {
  const settings = db.live({ type: "Setting", where: { key: BACKGROUND_KEY } });
  const [message, setMessage] = signal("");
  // What's shown and edited: the setting, or a change not saved yet.
  const [bg, setBg] = signal<Background>({ kind: "theme" });
  let pending: ReturnType<typeof setTimeout> | null = null;
  effect(() => {
    const saved = backgroundOf(settings()[0]);
    untrack(() => {
      if (pending === null) setBg(saved);
    });
  });
  onCleanup(() => {
    if (pending !== null) clearTimeout(pending);
  });

  // Grain: its own setting, kept as the kind changes.
  const grainSettings = db.live({ type: "Setting", where: { key: GRAIN_KEY } });
  const [grain, setGrain] = signal(0);
  let grainPending: ReturnType<typeof setTimeout> | null = null;
  effect(() => {
    const saved = grainOf(grainSettings()[0]);
    untrack(() => {
      if (grainPending === null) setGrain(saved);
    });
  });
  onCleanup(() => {
    if (grainPending !== null) clearTimeout(grainPending);
  });
  const saveGrain = async (value: number) => {
    try {
      const doc = grainSettings()[0];
      if (doc) await db.update(doc.id, { value });
      else await db.put("Setting", { key: GRAIN_KEY, value });
      setMessage("");
    } catch (e) {
      setMessage(`Couldn't save the grain: ${errorText(e)}`);
    }
  };
  /** Show grain `g` and save it once the slider stops. */
  const changeGrain = (g: number) => {
    setGrain(g);
    if (grainPending !== null) clearTimeout(grainPending);
    grainPending = setTimeout(() => {
      grainPending = null;
      void saveGrain(grain());
    }, SAVE_AFTER_MS);
  };

  // Whether the Apps menu is a pie menu.
  const menuSettings = db.live({ type: "Setting", where: { key: PIE_MENU_KEY } });
  const savePieMenu = async (value: boolean) => {
    try {
      const doc = menuSettings()[0];
      if (doc) await db.update(doc.id, { value });
      else await db.put("Setting", { key: PIE_MENU_KEY, value });
      setMessage("");
    } catch (e) {
      setMessage(`Couldn't save the Apps menu's choice: ${errorText(e)}`);
    }
  };

  const save = async (b: Background) => {
    const value = savedAs(b);
    try {
      const doc = settings()[0];
      if (doc) await db.update(doc.id, { value });
      else await db.put("Setting", { key: BACKGROUND_KEY, value });
      setMessage("");
    } catch (e) {
      setMessage(`Couldn't save the background: ${errorText(e)}`);
    }
  };
  /** Show `b` and save it, now or, `later`, once changes stop. */
  const change = (b: Background, later = false) => {
    setBg(b);
    if (pending !== null) clearTimeout(pending);
    pending = null;
    if (!later) {
      void save(b);
      return;
    }
    pending = setTimeout(() => {
      pending = null;
      void save(bg());
    }, SAVE_AFTER_MS);
  };

  // One colour picker for every colour here, drawn last so it's over the gradient editor too.
  const picker = colorPicker({ swatches: SWATCHES, palettes: installedPalettes() });
  // The gradient editor's dialog, and the gradient as it was when it opened, for Cancel.
  const [editing, setEditing] = signal(false);
  let before: GradientValue | null = null;
  const openEditor = () => {
    before = gradient();
    setEditing(true);
  };
  const closeEditor = (keep: boolean) => {
    picker.close();
    if (!keep && before) change(before);
    before = null;
    setEditing(false);
  };

  const kind = () => bg().kind;
  const is = (k: Kind) => () => kind() !== k;
  const gradient = () => {
    const b = bg();
    return b.kind === "gradient" ? b : null;
  };
  const editGradient = (f: (g: GradientValue) => GradientValue, later = false) => {
    const g = gradient();
    if (g) change(f(g), later);
  };

  // The globe's maps, once tools/install-globe-imagery has stored them.
  const globeSettings = db.live({ type: "Setting", where: { key: GLOBE_MAPS_KEY } });
  const globeMaps = () => globeMapsOf(globeSettings()[0]);
  // Globe chosen without them: what it needs shows, until another kind is chosen.
  const [noGlobe, setNoGlobe] = signal(false);

  // The photo picker: the newest photos' thumbnails, from the library.
  const photos = db.live({ type: "Image", fields: ["blob", "display", "thumb", "taken"], orderBy: [["taken", "desc"]], limit: PHOTOS });
  const [picking, setPicking] = signal(false);
  const pick = (blob: string) => {
    const b = bg();
    change(b.kind === "photo" ? { ...b, blob } : switchKind(b, "photo", blob)!);
    setPicking(false);
  };
  const pickAt = (p: Photo | undefined) => {
    if (p) pick(p.blob);
  };

  return vstack(
    { gap: 12, hidden: () => !shown() },
    label({ text: "Desktop", size: 18, weight: "bold" }),
    // The preview, at the screen's shape.
    vstack(
      { gap: 0 },
      rect({
        w: 320,
        h: 160,
        radius: 8,
        color: () => previewOf(bg()).gradient[0]!,
        gradient: () => previewOf(bg()).gradient,
        gradient_stops: () => previewOf(bg()).gradient_stops,
        gradient_angle: () => previewOf(bg()).gradient_angle,
        gradient_shape: () => previewOf(bg()).gradient_shape,
        hidden: () => kind() === "photo",
      }),
      each(
        () => {
          const b = bg();
          return b.kind === "photo" ? [b] : [];
        },
        (b) => b.blob + b.fit,
        (b) => image({ blob: b().blob, w: 320, h: 160, radius: 8, fit: b().fit }),
      ),
    ),
    // Under the preview, not below the choices, where it could be scrolled out of sight.
    label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" }),
    row(
      "Background",
      select({
        options: KINDS.map((k) => k.label),
        value: () => KINDS.find((k) => k.kind === kind())!.label,
        onChange: (l) => {
          const k = KINDS.find((x) => x.label === l)?.kind;
          if (!k || k === kind()) return;
          setNoGlobe(false);
          const next = switchKind(bg(), k, undefined, globeMaps());
          // A photo waits until one is picked; the globe needs its maps.
          if (next) change(next);
          else if (k === "photo") setPicking(true);
          else setNoGlobe(true);
        },
      }),
    ),

    // Theme
    vstack({ hidden: is("theme") }, muted("The light or dark theme's own gradient, which follows it.")),

    // Colour
    vstack(
      { gap: 8, hidden: is("color") },
      colorField(
        picker,
        () => {
          const b = bg();
          return b.kind === "color" ? b.color : "#000000";
        },
        (color) => change({ kind: "color", color }),
      ),
    ),

    // Gradient: a ready-made one, or one of its own from the editor; then its
    // shape, which isn't part of the gradient, so it stays as a preset changes.
    vstack(
      { gap: 10, hidden: is("gradient") },
      each(
        () => rowsOf(GRADIENT_PRESETS.slice(), PRESET_COLUMNS),
        (r) => r.map((p) => p.name).join(","),
        (r) =>
          hstack(
            { gap: 8 },
            ...Array.from({ length: PRESET_COLUMNS }, (_, i) => {
              const p = () => r()[i];
              const chosen = () => {
                const g = gradient();
                return g !== null && p() !== undefined && presetOf(g) === p();
              };
              return vstack(
                { gap: 4, hidden: () => p() === undefined },
                rect({
                  w: 76,
                  h: 44,
                  radius: 6,
                  gradient: () => p()?.colors ?? ["#000000", "#000000"],
                  gradient_stops: () => p()?.stops ?? [0, 1],
                  gradient_angle: 90,
                  border_color: () => (chosen() ? "$accent" : "$border"),
                  border_width: () => (chosen() ? 3 : 1),
                  onClick: () => {
                    const it = p();
                    if (it) editGradient((g) => applyPreset(g, it));
                  },
                }),
                button({
                  label: () => p()?.name ?? "",
                  class: () => (chosen() ? "primary" : "flat"),
                  w: 76,
                  onClick: () => {
                    const it = p();
                    if (it) editGradient((g) => applyPreset(g, it));
                  },
                }),
              );
            }),
          ),
        { gap: 8 },
      ),
      hstack(
        { gap: 10, align: "center" },
        button({ icon: "pencil", label: "Customize…", onClick: openEditor }),
        muted(() => {
          const g = gradient();
          return g && !presetOf(g) ? "Your own gradient." : "";
        }),
      ),
      row(
        "Shape",
        choose(SHAPES, () => gradient()?.shape ?? "linear", (shape) => editGradient((g) => ({ ...g, shape }))),
      ),
      // Rings have no direction, so the angle only shows for straight bands.
      vstack(
        { hidden: () => (gradient()?.shape ?? "linear") !== "linear" },
        row(
          "Angle",
          slider({
            w: 200,
            min: 0,
            max: 359,
            step: 1,
            value: () => Math.round(gradient()?.angle ?? 180),
            onChange: (v) => editGradient((g) => ({ ...g, angle: v }), true),
          }),
          label({ text: () => `${Math.round(gradient()?.angle ?? 180)}°`, color: "$muted" }),
        ),
      ),
    ),

    // Animated gradient
    vstack(
      { gap: 10, hidden: is("drift") },
      row(
        "Colours",
        choose(
          PALETTES.map((p) => ({ value: p.name, label: p.label })),
          () => {
            const b = bg();
            return b.kind === "drift" ? b.palette : PALETTES[0]!.name;
          },
          (palette) => {
            const b = bg();
            if (b.kind === "drift") change({ ...b, palette });
          },
        ),
      ),
      row(
        "Speed",
        choose(SPEEDS, () => {
          const b = bg();
          return b.kind === "drift" ? b.speed : "medium";
        }, (speed) => {
          const b = bg();
          if (b.kind === "drift") change({ ...b, speed });
        }),
      ),
      muted("Changes a few times a second. It stops while windows cover the desktop or one is being moved."),
    ),

    // Snow
    vstack(
      { gap: 10, hidden: is("snow") },
      row(
        "Amount",
        choose(DENSITIES, () => {
          const b = bg();
          return b.kind === "snow" ? b.density : "medium";
        }, (density) => {
          const b = bg();
          if (b.kind === "snow") change({ ...b, density });
        }),
      ),
      row(
        "Speed",
        choose(SPEEDS, () => {
          const b = bg();
          return b.kind === "snow" ? b.speed : "medium";
        }, (speed) => {
          const b = bg();
          if (b.kind === "snow") change({ ...b, speed });
        }),
      ),
      toggle({
        label: "Snow settles on windows",
        checked: () => {
          const b = bg();
          return b.kind === "snow" ? b.settle : true;
        },
        onChange: (settle) => {
          const b = bg();
          if (b.kind === "snow") change({ ...b, settle });
        },
      }),
      muted("Snow falling over a night sky. It stops while windows cover the desktop or one is being moved."),
      muted("Settled snow melts when this is off. Shake a window to knock its snow off."),
    ),

    // Globe
    vstack(
      { gap: 6, hidden: () => kind() !== "globe" && !noGlobe() },
      muted("The Earth as the sun lights it now, with the night side's city lights. It's seen from your time zone and turns once every 10 seconds."),
      muted(() =>
        globeMaps()
          ? "Pictures: NASA Earth Observatory (Blue Marble: Next Generation, and Black Marble)."
          : "The globe's pictures aren't on this computer yet. tools/install-globe-imagery fetches and stores them.",
      ),
    ),

    // Grain, over any kind but a photo or the globe.
    vstack(
      { gap: 6, hidden: () => !takesGrain(bg()) },
      row(
        "Grain",
        slider({
          w: 200,
          min: 0,
          max: 100,
          step: 1,
          value: () => Math.round(grain() * 100),
          onChange: (v) => changeGrain(v / 100),
        }),
        label({ text: () => `${Math.round(grain() * 100)}%`, color: "$muted" }),
      ),
      muted("Still, film-like noise over the background. It never moves, so it costs nothing once drawn."),
    ),

    // Photo
    vstack(
      { gap: 10, hidden: () => kind() !== "photo" && !picking() },
      row(
        "Fit",
        choose(FITS, () => {
          const b = bg();
          return b.kind === "photo" ? b.fit : "cover";
        }, (fit) => {
          const b = bg();
          if (b.kind === "photo") change({ ...b, fit });
        }),
      ),
      vstack(
        {
          gap: 6,
          hidden: () => {
            const b = bg();
            return b.kind !== "photo" || b.fit !== "contain";
          },
        },
        label({ text: "Around it" }),
        colorField(
          picker,
          () => {
            const b = bg();
            return b.kind === "photo" ? b.fill : "#000000";
          },
          (fill) => {
            const b = bg();
            if (b.kind === "photo") change({ ...b, fill });
          },
        ),
      ),
      label({ text: "Choose a photo", weight: "bold" }),
      muted(() => (photos().length === 0 ? "There are no photos in the library yet." : "Your newest photos. Photos can also set any photo as the background.")),
      // In rows of PHOTO_COLUMNS, each a thumbnail and a button to use it.
      each(
        () => rowsOf(photos().flatMap((d) => photoOf(d) ?? []), PHOTO_COLUMNS),
        (r) => r.map((p) => p.id).join(","),
        (r) =>
          hstack(
            { gap: 8 },
            ...Array.from({ length: PHOTO_COLUMNS }, (_, i) =>
              vstack(
                { gap: 4, hidden: () => r()[i] === undefined },
                image({
                  blob: () => r()[i]?.thumb ?? r()[0]!.thumb,
                  w: 96,
                  h: 72,
                  radius: 4,
                  fit: "cover",
                  onClick: () => pickAt(r()[i]),
                }),
                button({
                  label: () => {
                    const b = bg();
                    return b.kind === "photo" && b.blob === r()[i]?.blob ? "Chosen" : "Use";
                  },
                  class: "flat",
                  w: 96,
                  onClick: () => pickAt(r()[i]),
                }),
              ),
            ),
          ),
        { gap: 8 },
      ),
    ),
    // The Apps menu, a list or a pie.
    label({ text: "Apps menu", weight: "bold" }),
    toggle({
      label: "Pie menu",
      checked: () => menuSettings()[0]?.data.value === true,
      onChange: (on) => void savePieMenu(on),
    }),
    muted("Right-click the desktop for a ring of choices round the pointer, instead of a list. Click one, or hold the button, move toward it and let go."),
    // The gradient editor: each colour with its place along it. Last but the
    // picker, so it's drawn over the section.
    dialog(
      { hidden: () => !editing(), onCancel: () => closeEditor(false), gap: 12, padding: 16, w: 440 },
      label({ text: "Edit gradient", size: 16, weight: "bold" }),
      rect({
        w: 400,
        h: 40,
        radius: 6,
        gradient: () => gradient()?.colors ?? ["#000000", "#000000"],
        gradient_stops: () => gradient()?.stops ?? [0, 1],
        gradient_angle: 90,
        border_color: "$border",
        border_width: 1,
      }),
      each(
        () => (gradient()?.colors ?? []).map((_, i) => i),
        (i) => String(i),
        (i) =>
          hstack(
            { gap: 8, align: "center" },
            colorField(
              picker,
              () => gradient()?.colors[i()] ?? "#000000",
              (c) => editGradient((g) => recolor(g, i(), c)),
            ),
            slider({
              w: 130,
              min: 0,
              max: 100,
              step: 1,
              value: () => Math.round((gradient()?.stops[i()] ?? 0) * 100),
              onChange: (v) => editGradient((g) => moveStop(g, i(), v / 100), true),
            }),
            label({ text: () => `${Math.round((gradient()?.stops[i()] ?? 0) * 100)}%`, w: 40, color: "$muted" }),
            button({
              icon: "x",
              class: "flat",
              hidden: () => (gradient()?.colors.length ?? 0) <= 2,
              onClick: () => editGradient((g) => removeStop(g, i())),
            }),
          ),
        { gap: 8 },
      ),
      button({
        icon: "plus",
        label: "Add a colour",
        hidden: () => (gradient()?.colors.length ?? MAX_COLORS) >= MAX_COLORS,
        onClick: () => editGradient(addStop),
      }),
      muted("Each colour, and where it sits along the gradient. The desktop follows as you edit."),
      hstack(
        { gap: 8 },
        button({ label: "Cancel", onClick: () => closeEditor(false) }),
        button({ label: "Done", class: "primary", onClick: () => closeEditor(true) }),
      ),
    ),
    picker.node,
  );
}
