// The Data tab: the database as the chosen window's app sees it. Its grants
// head the tab; the types it can read, with counts, are on the left; the chosen
// type's documents (newest change first, followed live) are on the right, with
// the chosen one's fields under them as a tree table: its data open, objects and
// arrays opening to show what's in them; right-click a field to copy its value.
// "Created by it" leaves out what its grants let it see.

import {
  checkbox,
  hstack,
  label,
  setClipboard,
  signal,
  split,
  treeModel,
  treeTable,
  virtualList,
  vstack,
  type UiNode,
} from "@idealos/sdk";
import { clock } from "./logs.ts";
import { copyText, docFields, fieldsOf, hasFields, MAX_DOCS, summary, typeName, valueText, type Field } from "./data.ts";
import type { DataStore } from "./dataStore.ts";

const ROW = 26;

/** `reason()` says why there's no data to show, or "" when there may be. */
export function dataPane(d: DataStore, reason: () => string): UiNode {
  const typeRow = (i: number) => d.types()[i];
  const docRow = (i: number) => d.docs()[i];
  const empty = () => reason() || d.error() || (d.app() && d.types().length === 0 ? "It can't see any documents." : "");
  return vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: [6, 10], align: "center", hidden: () => reason() !== "" },
      label({ text: d.grants, size: 12, color: "$muted", truncate: true, grow: 1 }),
      checkbox({ label: "Created by it", checked: d.createdOnly, onChange: d.setCreatedOnly }),
    ),
    vstack(
      { padding: 16, hidden: () => empty() === "" },
      label({ text: empty, color: () => (d.error() && !reason() ? "$danger" : "$muted") }),
    ),
    split(
      { ratio: 0.25, grow: 1, hidden: () => empty() !== "" },
      virtualList(
        {
          count: () => d.types().length,
          rowHeight: ROW,
          selectable: "single",
          grow: 1,
          selected: () => {
            const i = d.types().findIndex((t) => t.type === d.type());
            return i < 0 ? [] : [i];
          },
          onSelectionChange: (picked) => d.chooseType(typeRow(picked[0])?.type),
        },
        (i) =>
          hstack(
            { gap: 8, align: "center", padding: [0, 10] },
            label({ text: () => typeRow(i)?.type ?? "", truncate: true, grow: 1 }),
            label({ text: () => String(typeRow(i)?.count ?? ""), size: 12, color: "$muted" }),
          ),
      ),
      split(
        { vertical: true, ratio: 0.45, grow: 1 },
        vstack(
          { grow: 1 },
          label({
            text: () => (d.docs().length >= MAX_DOCS ? `The ${MAX_DOCS} changed last` : ""),
            size: 12,
            color: "$muted",
            hidden: () => d.docs().length < MAX_DOCS,
          }),
          virtualList(
            {
              count: () => d.docs().length,
              rowHeight: ROW,
              selectable: "single",
              grow: 1,
              selected: () => {
                const i = d.docs().findIndex((x) => x.id === d.selected()?.id);
                return i < 0 ? [] : [i];
              },
              onSelectionChange: (picked) => d.select(docRow(picked[0])?.id),
            },
            (i) =>
              hstack(
                { gap: 8, align: "center", padding: [0, 10] },
                label({ text: () => (docRow(i) ? summary(docRow(i)!) : ""), truncate: true, grow: 1 }),
                label({ text: () => (docRow(i) ? clock(docRow(i)!.updated) : ""), size: 12, color: "$muted" }),
              ),
          ),
        ),
        fieldsPane(d),
      ),
    ),
  );
}

/** The chosen document's fields: a row each, objects and arrays opening to show theirs. */
function fieldsPane(d: DataStore): UiNode {
  // Rows stay open by path, so they stay open as the document changes and
  // when another document of the type is chosen.
  const tree = treeModel<Field>(
    {
      roots: () => {
        const doc = d.selected();
        return doc ? docFields(doc) : [];
      },
      key: (f) => f.path,
      hasChildren: hasFields,
      children: fieldsOf,
    },
    { open: ["/data"] },
  );
  // The field right-clicked (a right-click selects the row first): what's copied.
  const [chosen, setChosen] = signal<Field | undefined>(undefined);
  const cell = (text: () => string, color = "$text") => label({ text, color, truncate: true });
  return vstack(
    { grow: 1 },
    vstack(
      { padding: [8, 12], hidden: () => d.selected() !== undefined },
      label({ text: "Choose a document to see all of it.", color: "$muted" }),
    ),
    treeTable(
      {
        tree,
        rowHeight: ROW,
        grow: 1,
        hidden: () => d.selected() === undefined,
        columns: [
          { key: "field", title: "Field", width: 160, grow: 1 },
          { key: "value", title: "Value", width: 220, grow: 2 },
          { key: "type", title: "Type", width: 70 },
        ],
        onSelect: (_, f) => setChosen(f),
        contextMenu: ["Copy value"],
        onContextMenu: () => {
          const f = chosen();
          if (f) void setClipboard(copyText(f.value));
        },
      },
      (f) => [
        cell(() => f()?.name ?? ""),
        cell(() => (f() ? valueText(f()!.value) : "")),
        cell(() => (f() ? typeName(f()!.value) : ""), "$muted"),
      ],
    ),
  );
}
