// Widget gallery: every widget the compositor draws, to try them by hand.
//
// The text area is bound to a "Gallery scratchpad" note: typing goes straight to
// the database, so it's still there after the app (or the device) restarts.

import style from "./style.css";
import {
  button,
  checkbox,
  countText,
  db,
  dialog,
  grid,
  hstack,
  icon,
  image,
  label,
  loadChildren,
  memo,
  menu,
  nextSort,
  numberText,
  rect,
  scroll,
  select,
  signal,
  progressBar,
  slider,
  split,
  table,
  textArea,
  textField,
  toggle,
  toolbar,
  treeModel,
  treeTable,
  virtualList,
  vstack,
  node,
  openWindow,
  type Sort,
  type UiNode,
} from "@idealos/sdk";

/** Pretend cities for the table: a name, a country, and some numbers. */
const CITIES = ["Avalon", "Brightwater", "Cinderford", "Dunmore", "Eastwick", "Fairhaven", "Glenrock", "Highmoor", "Ironbridge", "Juniper Bay", "Kingsport", "Larkspur"].map((name, i) => ({
  name,
  country: ["Norland", "Westmark", "Sundale", "Eastreach"][i % 4],
  people: 40_000 + ((i * 7919) % 900_000),
  area: 20 + ((i * 131) % 400),
  founded: 1100 + ((i * 97) % 800),
}));
type City = (typeof CITIES)[number];

/** A pretend file in the tree table: a folder's entries are made up when it's opened. */
interface Entry {
  path: string;
  name: string;
  folder: boolean;
  size: number;
}

/** A pretend folder's entries: three folders and five files, a level deeper each time. */
function entriesOf(parent: Entry): Entry[] {
  const depth = parent.path.split("/").length;
  const folders = depth < 5 ? ["Photos", "Projects", "Notes"] : [];
  const files = ["report.pdf", "todo.txt", "cat.jpg", "song.flac", "plan.md"];
  return [
    ...folders.map((name) => ({ path: `${parent.path}/${name}`, name, folder: true, size: 0 })),
    ...files.map((name, i) => ({ path: `${parent.path}/${name}`, name, folder: false, size: ((depth * 7919 + i * 104_729) % 900) + 4 })),
  ];
}

const SCRATCHPAD = "Gallery scratchpad";

async function scratchpad(): Promise<string> {
  const found = await db.query({ type: "Note", where: { title: SCRATCHPAD }, limit: 1 });
  if (found.length > 0) return found[0].id;
  return (await db.put("Note", { title: SCRATCHPAD, body: "Type here. It's saved as you go." })).id;
}

/** A picture to show: the first stored Image document's blob, if there is one. */
async function picture(): Promise<string | undefined> {
  const found = await db.query({ type: "Image", limit: 1 });
  const blob = found[0]?.data.blob as { $blob?: string } | undefined;
  return blob?.$blob;
}

/** Pretend folders in a tree table: a folder's entries are "fetched" (half a
 * second's wait) the first time it opens, and only then. */
function folderTree(): UiNode {
  const children = loadChildren<Entry>(
    (e) => e.path,
    (e) => new Promise((done) => setTimeout(() => done(entriesOf(e)), 500)),
  );
  const tree = treeModel<Entry>(
    {
      roots: () => [{ path: "Home", name: "Home", folder: true, size: 0 }],
      key: (e) => e.path,
      hasChildren: (e) => e.folder,
      children,
    },
    { open: ["Home"] },
  );
  const [chose, setChose] = signal("Open a folder (its chevron, Right, or Enter); double-click a file");
  const cell = (text: () => string, align: "left" | "right" = "left", color = "$text") => label({ text, align, color, truncate: true });
  return vstack(
    { gap: 6 },
    treeTable(
      {
        tree,
        rowHeight: 26,
        h: 200,
        columns: [
          { key: "name", title: "Name", width: 180, grow: 1 },
          { key: "kind", title: "Kind", width: 80 },
          { key: "size", title: "Size", width: 80, align: "right" },
        ],
        onSelect: (_, e) => e && setChose(e.path),
        onActivate: (e) => setChose(`Opened ${e.path}`),
      },
      (e) => [
        hstack(
          { gap: 6, align: "center" },
          icon({ name: () => (e()?.folder ? "folder" : "file"), size: 14, color: "$muted" }),
          cell(() => e()?.name ?? ""),
        ),
        cell(() => (e() ? (e()!.folder ? "Folder" : e()!.name.split(".").pop()!.toUpperCase()) : ""), "left", "$muted"),
        cell(() => (e() && !e()!.folder ? `${e()!.size} KB` : ""), "right"),
      ],
    ),
    label({ text: chose, color: "$muted", size: 13 }),
  );
}

function section(title: string, ...children: UiNode[]): UiNode {
  return vstack({ gap: 8 }, label({ text: title, size: 13, weight: "bold", color: "$muted" }), ...children);
}

/** Cities in a table: sortable, resizable, selectable, and wider than the window. */
function cityTable(): UiNode {
  const [sort, setSort] = signal<Sort | undefined>(undefined);
  const [selected, setSelected] = signal<number[]>([]);
  const rows = memo(() => {
    const s = sort();
    if (!s) return CITIES;
    const key = s.key as keyof City;
    const sorted = [...CITIES].sort((a, b) => (a[key] < b[key] ? -1 : a[key] > b[key] ? 1 : 0));
    return s.dir === "desc" ? sorted.reverse() : sorted;
  });
  const [chose, setChose] = signal("Right-click a row (or Control-click) for its menu");
  const cell = (text: () => string, align: "left" | "right" = "left") => label({ text, align, truncate: true });
  const grid = table(
    {
      count: () => rows().length,
      rowHeight: 26,
      h: 200,
      columns: [
        { key: "name", title: "City", width: 150, grow: 1, sortable: true },
        { key: "country", title: "Country", width: 130, sortable: true },
        { key: "people", title: "People", width: 110, align: "right", sortable: true },
        { key: "area", title: "Area (km²)", width: 110, align: "right", sortable: true },
        { key: "founded", title: "Founded", width: 100, align: "right", sortable: true },
      ],
      sort,
      onSort: (key) => {
        setSort((s) => nextSort(s, key));
        setSelected([]);
      },
      selectable: "multiple",
      selected,
      onSelectionChange: setSelected,
      contextMenu: ["Open", "Pin", "Show on map"],
      onContextMenu: (item) => {
        const names = selected().map((j) => rows()[j]?.name).filter(Boolean);
        setChose(`${item}: ${names.join(", ")}`);
      },
    },
    (i) => {
      const c = () => rows()[i];
      return hstack(
        { align: "center" },
        cell(() => c()?.name ?? ""),
        cell(() => c()?.country ?? ""),
        cell(() => numberText(c()?.people ?? 0), "right"),
        cell(() => String(c()?.area ?? ""), "right"),
        cell(() => String(c()?.founded ?? ""), "right"),
      );
    },
  );
  return vstack({ gap: 6 }, grid, label({ text: chose, color: "$muted", size: 13 }));
}

const note = await scratchpad();
const blob = await picture();

// Roomy spacing: the padding the system gives every control, which sizes it, set
// by the gallery's own sheet while the toolbar's toggle is on. The window
// restyles as it changes.
const ROOMY = ":root { --control-pad-x: 0.875rem; --control-pad-y: 0.5rem; --control-gap: 6px }";
const [roomy, setRoomy] = signal(false);

await openWindow({ title: "Widget Gallery", width: 520, height: 620, style: () => (roomy() ? `${style}\n${ROOMY}` : style) }, () => {
  const [clicks, setClicks] = signal(0);
  const [wifi, setWifi] = signal(true);
  const [dark, setDark] = signal(false);
  const [volume, setVolume] = signal(40);
  const [fruit, setFruit] = signal("Apple");
  const [action, setAction] = signal("");
  const [name, setName] = signal("");
  const [submitted, setSubmitted] = signal("");
  const [showDialog, setShowDialog] = signal(false);
  const [ratio, setRatio] = signal(0.4);
  const [moved, setMoved] = signal(false);
  const colors = ["$accent", "#10b981", "#f59e0b", "#ef4444", "#8b5cf6", "#06b6d4"];

  return vstack(
    {},
    toolbar(
      {},
      button({ label: "Open dialog", onClick: () => setShowDialog(true) }),
      label({ text: () => countText(clicks(), "click", "clicks"), color: "$muted" }),
      toggle({ label: "Roomy", checked: roomy, onChange: setRoomy }),
    ),
    scroll(
      { padding: 16, gap: 18, h: "fill" },
      section(
        "Buttons",
        hstack(
          { gap: 8 },
          button({ label: "Click me", onClick: () => setClicks((n) => n + 1) }),
          button({ label: "Accent", class: "primary", onClick: () => setClicks((n) => n + 1) }),
        ),
      ),
      section(
        "Icons (Lucide, drawn by the compositor)",
        hstack(
          { gap: 8, align: "center" },
          button({ icon: "skip-back", onClick: () => setClicks((n) => n + 1) }),
          button({ icon: "play", class: "primary", onClick: () => setClicks((n) => n + 1) }),
          button({ icon: "skip-forward", onClick: () => setClicks((n) => n + 1) }),
          button({ icon: "shuffle", label: "Shuffle", onClick: () => setClicks((n) => n + 1) }),
          menu({ icon: "ellipsis", options: ["Play next", "Add to playlist"], onChoose: setAction }),
        ),
        hstack(
          { gap: 12, align: "center" },
          icon({ name: "music" }),
          icon({ name: "list-music", color: "$accent" }),
          icon({ name: "disc-3", size: 20 }),
          icon({ name: "star", size: 24, color: "#f59e0b" }),
          label({ text: "A label too long for its place, cut short with an ellipsis", truncate: true, w: 220 }),
        ),
      ),
      section(
        "Select",
        hstack({ gap: 12 }, select({ options: ["Apple", "Banana", "Cherry"], value: fruit, onChange: setFruit }), label({ text: () => `You picked ${fruit()}` })),
      ),
      section(
        "Menu",
        hstack(
          { gap: 12 },
          menu({ label: "Edit", options: ["Cut", "Copy", "Paste"], onChoose: setAction }),
          label({ text: () => (action() ? `Last action: ${action()}` : "Choose an action") }),
        ),
      ),
      section(
        "Text field",
        textField({ placeholder: "Your name", value: name, onChange: setName, onSubmit: (v) => {
          setSubmitted(v);
          setName("");
        } }),
        label({ text: () => (submitted() ? `Hello, ${submitted()}!` : "Press Enter to submit"), color: "$muted" }),
      ),
      section(
        "Table (sort by a title, drag a divider, select rows, right-click for a menu; wider than its place, so it scrolls sideways)",
        cityTable(),
      ),
      section("Tree table (folders load when first opened; Right and Left open and close them)", folderTree()),
      section(
        "Style (the gallery's own style.css)",
        label({ text: "A serif heading", class: "serif" }),
        label({ text: "let x = 42; // monospace", class: "code" }),
        label({ text: "An italic note, in the muted colour.", class: "note" }),
      ),
      section(
        "Effects (style.css: background-grain on a gradient, a flat colour and a button; a button that lights up on hover; inset, two-layer and mixed box-shadows; text-shadow and text-outline; a conic colour wheel and checkerboard; red to blue in sRGB, Oklab and Oklch, and with a hint at 20%; text filled with gradients by background-clip: text)",
        hstack(
          { gap: 12, align: "center", debug: "effects" },
          rect({ class: "grain-sunset", w: 120, h: 72 }),
          rect({ class: "grain-paper", w: 120, h: 72 }),
          button({ label: "Grainy", class: "grain-button", onClick: () => setClicks((n) => n + 1) }),
          button({ label: "Glow", class: "glow-button", onClick: () => setClicks((n) => n + 1) }),
        ),
        hstack(
          { gap: 16, align: "center", padding: 8, debug: "shadows" },
          rect({ class: "shadow-pressed", w: 96, h: 56 }),
          rect({ class: "shadow-focus", w: 96, h: 56 }),
          rect({ class: "shadow-mixed", w: 96, h: 56 }),
        ),
        hstack(
          { gap: 24, align: "center", padding: 16, debug: "text-effects" },
          label({ text: "Neon", class: "text-neon" }),
          label({ text: "Badge", class: "text-badge" }),
          label({ text: "Lifted", class: "text-lifted" }),
        ),
        hstack(
          { gap: 12, align: "center", debug: "gradients" },
          rect({ class: "grad-wheel", w: 72, h: 72 }),
          rect({ class: "grad-checks", w: 72, h: 72 }),
          vstack(
            { gap: 4 },
            rect({ class: "grad-srgb", w: 200, h: 14 }),
            rect({ class: "grad-oklab", w: 200, h: 14 }),
            rect({ class: "grad-oklch", w: 200, h: 14 }),
            rect({ class: "grad-hint", w: 200, h: 14 }),
          ),
        ),
        vstack(
          { gap: 4, debug: "gradient-text" },
          hstack(
            { gap: 16, align: "center" },
            label({ text: "Sunset", class: "text-sunset" }),
            label({ text: "Spectrum", class: "text-spectrum" }),
          ),
          label({ text: "Small gradient text, drawn through the glyph atlas", class: "text-small" }),
        ),
      ),
      section(
        "Transitions (the compositor moves it; the app only sets where to)",
        hstack(
          { gap: 12, align: "center" },
          button({ label: "Move", onClick: () => setMoved((m) => !m) }),
          node("group", { w: 260, h: 28 }, [
            rect({
              x: () => (moved() ? 220 : 0),
              y: 0,
              w: 40,
              h: 28,
              radius: 6,
              color: () => (moved() ? "#10b981" : "$accent"),
              transition: { x: [400, "ease-in-out"], color: 400 },
            }),
          ]),
        ),
      ),
      section(
        "Checkbox and toggle",
        checkbox({ label: "Wi-Fi", checked: wifi, onChange: setWifi }),
        toggle({ label: () => (dark() ? "Dark mode on" : "Dark mode off"), checked: dark, onChange: setDark }),
      ),
      section(
        "Slider",
        hstack({ gap: 12 }, slider({ value: volume, min: 0, max: 100, step: 5, w: 220, onChange: setVolume }), label({ text: () => `Volume ${volume()}` })),
      ),
      section(
        "Progress bar (bytes following the slider; no total yet; files, with the one under way)",
        vstack(
          { gap: 12, w: 320 },
          progressBar({ value: () => ({ done: Math.round((volume() / 100) * 4_500_000), total: 4_500_000 }) }),
          progressBar({ value: { done: 3_100_000 } }),
          progressBar({
            value: { done: 12, total: 40, unit: "items", step: "IMG_2041.HEIC", item: { done: 2_300_000, total: 3_800_000 } },
            noun: "files",
          }),
        ),
      ),
      section("Text area (saved to the database)", textArea({ bind: { doc: note, path: "body" }, h: 100 })),
      section(
        "Grid",
        grid({ columns: 3, gap: 8 }, ...colors.map((color) => rect({ color, h: 28, radius: 6 }))),
      ),
      section(
        "Split view (drag the divider)",
        split(
          { ratio, onChange: setRatio, h: 80 },
          vstack({ padding: 8 }, label({ text: () => `Left ${Math.round(ratio() * 100)}%` })),
          vstack({ padding: 8 }, label({ text: "Right" })),
        ),
      ),
      section(
        "Image (stretched, fit: cover, fit: contain)",
        blob
          ? hstack(
              { gap: 12 },
              image({ blob, w: 120, h: 100, radius: 8 }),
              image({ blob, w: 120, h: 100, radius: 8, fit: "cover" }),
              image({ blob, w: 120, h: 100, radius: 8, fit: "contain" }),
            )
          : label({ text: "Store an Image document to see one here.", color: "$muted" }),
      ),
      section(
        "Virtual list (1,000 rows; only the visible ones exist)",
        virtualList({ count: 1000, rowHeight: 24, h: 140 }, (i) => label({ text: `Row ${i + 1}` })),
      ),
    ),
    dialog(
      { hidden: () => !showDialog(), onCancel: () => setShowDialog(false) },
      label({ text: "A dialog", size: 18, weight: "bold" }),
      label({ text: "It takes the window's input until it's closed. Escape closes it too." }),
      button({ label: "Close", onClick: () => setShowDialog(false) }),
    ),
  );
});
