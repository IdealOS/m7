// The sidebar: a search, the built-in lists, and the projects in their areas.
// Choosing a row shows it in the main pane; to-dos dragged from there and
// dropped on a row move to it. Projects and areas are dragged to new places
// in the tree (a project into another area, too), or moved with their menu.

import { button, hstack, icon, label, memo, textField, virtualList, vstack, type TextControl, type UiNode } from "@idealos/sdk";
import type { Store } from "./store.ts";
import { counts, LISTS, progress, sameView, tree, treeMove, type TreeRow, type View } from "./todo.ts";

const ROW = 32;
const TREE_MENU = ["Move up", "Move down", "Delete"];

export function sidebar(s: Store, search: TextControl): UiNode {
  const n = memo(() => counts(s.todos(), s.today()));
  const rows = memo(() => tree(s.areas(), s.projects()));
  const rowView = (r: TreeRow): View => (r.kind === "area" ? { kind: "area", id: r.area.id } : { kind: "project", id: r.project.id });
  const listIndex = () => LISTS.findIndex((l) => l.kind === s.view().kind);
  const treeIndex = () => rows().findIndex((r) => sameView(rowView(r), s.view()));

  const listRow = (i: number) => {
    const l = LISTS[i];
    const count = () => (l.kind === "inbox" ? n().inbox : l.kind === "today" ? n().today : 0);
    return hstack(
      { gap: 10, align: "center", padding: [0, 8] },
      icon({ name: l.icon, color: `$${l.kind}` }),
      label({ text: l.name, grow: 1, truncate: true }),
      label({ text: () => (l.kind === "today" && n().late > 0 ? `${n().late} late` : ""), size: 12, color: "$late" }),
      label({ text: () => (count() > 0 ? String(count()) : ""), size: 12, color: "$muted" }),
    );
  };

  const treeRow = (i: number) => {
    const r = () => rows()[i];
    const isArea = () => r()?.kind === "area";
    const done = () => {
      const row = r();
      return row?.kind === "project" ? progress(row.project.id, s.todos()) : { done: 0, total: 0 };
    };
    // A project's icon fills in as it gets done: empty, a quarter, half, most, all.
    const projectIcon = () => {
      const { done: d, total } = done();
      if (total === 0 || d === 0) return "circle";
      if (d === total) return "circle-check";
      return d / total < 0.5 ? "circle-dashed" : "circle-dot";
    };
    return hstack(
      { gap: 10, align: "center", padding: () => [0, 8, 0, isArea() ? 8 : 18], hidden: () => r() === undefined },
      icon({ name: () => (isArea() ? "box" : projectIcon()), color: () => (isArea() ? "$muted" : "$accent") }),
      label({
        text: () => {
          const row = r();
          if (!row) return "";
          return row.kind === "area" ? row.area.title || "New area" : row.project.title || "New project";
        },
        weight: () => (isArea() ? "bold" : "normal"),
        grow: 1,
        truncate: true,
      }),
      label({ text: () => (isArea() || done().total === 0 ? "" : `${done().done}/${done().total}`), size: 12, color: "$muted" }),
    );
  };

  /** The tree row the menu was opened on: the one chosen, since a right-click chooses it first. */
  const chosen = () => rows()[treeIndex()];
  const treeMenu = (item: string) => {
    const r = chosen();
    const i = treeIndex();
    if (!r) return;
    if (item === "Delete") return r.kind === "area" ? s.removeArea(r.area) : s.removeProject(r.project);
    // Up and down step over a neighbour of the same kind, as a drag there would.
    const step = item === "Move up" ? -1 : 1;
    let to = i + step;
    while (rows()[to] && rows()[to].kind !== r.kind) to += step;
    if (r.kind === "area" && step > 0 && rows()[to]) {
      // Past the next area's projects too.
      while (rows()[to + 1]?.kind === "project") to++;
    }
    if (rows()[to]) s.updateAll(treeMove(rows(), i, to));
  };

  return vstack(
    { gap: 6, padding: 10 },
    textField({ search: true, placeholder: "Search", control: search, value: s.search, onChange: s.setSearch }),
    virtualList(
      {
        count: LISTS.length,
        rowHeight: ROW,
        h: LISTS.length * ROW,
        selectable: "single",
        selected: () => (s.search().trim() === "" && listIndex() >= 0 ? [listIndex()] : []),
        onSelectionChange: (r) => {
          const l = LISTS[r[0]];
          if (l && (l.kind !== s.view().kind || s.search() !== "")) s.go({ kind: l.kind } as View);
        },
        // Dropped on a list, the dragged to-dos move there (onto Upcoming, tomorrow).
        onDrop: (r) => {
          const l = LISTS[r];
          if (l) s.move(s.selected(), { kind: l.kind } as View);
        },
      },
      listRow,
    ),
    vstack({ padding: [8, 0, 0, 0] }, label({ text: "Projects", size: 12, color: "$muted", weight: "bold" })),
    virtualList(
      {
        count: () => rows().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => (s.search().trim() === "" && treeIndex() >= 0 ? [treeIndex()] : []),
        onSelectionChange: (r) => {
          const row = rows()[r[0]];
          if (row && (!sameView(rowView(row), s.view()) || s.search() !== "")) s.go(rowView(row));
        },
        onReorder: (from, to) => s.updateAll(treeMove(rows(), from, to)),
        onDrop: (r) => {
          const row = rows()[r];
          if (row) s.move(s.selected(), rowView(row));
        },
        contextMenu: TREE_MENU,
        onContextMenu: treeMenu,
      },
      treeRow,
    ),
    label({ text: "No projects yet.", color: "$muted", size: 12, hidden: () => !s.ready() || rows().length > 0 }),
    hstack(
      { gap: 6 },
      button({
        icon: "plus",
        label: "Project",
        grow: 1,
        onClick: () => {
          const v = s.view();
          s.newProject(v.kind === "area" ? v.id : null);
        },
      }),
      button({ icon: "plus", label: "Area", grow: 1, onClick: s.newArea }),
    ),
  );
}
