// The Logs tab: what the chosen window's app printed, one record a row (its
// time, level and first line), newest at the bottom and kept in view while
// Follow is on. Choosing a row shows the whole record (a stack trace) below.

import {
  button,
  checkbox,
  effect,
  hstack,
  label,
  listControl,
  scroll,
  select,
  split,
  textField,
  untrack,
  virtualList,
  vstack,
  type TextControl,
  type UiNode,
} from "@idealos/sdk";
import type { LogStore } from "./logStore.ts";
import { clock, FILTERS, firstLine, levelColor, type Filter } from "./logs.ts";

const ROW = 24;

/** `reason()` says why there are no logs to show, or "" when there may be. */
export function logsPane(l: LogStore, reason: () => string, search: TextControl): UiNode {
  const row = (i: number) => l.shown()[i];
  const list = listControl();
  // Keep the newest record in view as records arrive (the list is the
  // compositor's, so it's told).
  effect(() => {
    const n = l.shown().length;
    if (n > 0 && untrack(l.follow)) list.scrollTo(n - 1);
  });
  const empty = () => {
    const why = reason() || l.error();
    if (why) return why;
    if (!l.any()) return "Nothing printed yet.";
    return l.shown().length === 0 ? "No records match." : "";
  };
  return vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: [6, 10], align: "center", hidden: () => reason() !== "" },
      select({ icon: "filter", options: FILTERS, value: l.filter, onChange: (f) => l.setFilter(f as Filter), w: 200 }),
      textField({ search: true, control: search, value: l.search, placeholder: "Search", onChange: l.setSearch, grow: 1 }),
      checkbox({
        label: "Follow",
        checked: l.follow,
        onChange: (on) => {
          l.setFollow(on);
          if (on && l.shown().length > 0) list.scrollTo(l.shown().length - 1);
        },
      }),
      button({ icon: "ban", label: "Clear", onClick: l.clear }),
    ),
    vstack(
      { padding: 16, hidden: () => empty() === "" },
      label({ text: empty, color: () => (l.error() && !reason() ? "$danger" : "$muted") }),
    ),
    split(
      { vertical: true, ratio: 0.7, grow: 1, hidden: () => empty() !== "" },
      virtualList(
        {
          count: () => l.shown().length,
          rowHeight: ROW,
          selectable: "single",
          control: list,
          grow: 1,
          selected: () => {
            const i = l.shown().findIndex((r) => r.seq === l.selected()?.seq);
            return i < 0 ? [] : [i];
          },
          onSelectionChange: (picked) => l.select(row(picked[0])?.seq),
        },
        (i) =>
          hstack(
            { gap: 8, align: "center", padding: [0, 10] },
            label({ text: () => clock(row(i)?.at_ms ?? 0), w: 92, size: 12, color: "$muted" }),
            label({ text: () => row(i)?.level ?? "", w: 56, size: 12, color: () => levelColor(row(i)?.level ?? "info") }),
            label({ text: () => firstLine(row(i)?.text ?? ""), truncate: true, grow: 1 }),
          ),
      ),
      scroll(
        { grow: 1, padding: [8, 12], gap: 4 },
        label({
          text: () => {
            const r = l.selected();
            return r ? `${r.level} · ${clock(r.at_ms)} · #${r.seq}` : "Choose a record to see all of it.";
          },
          size: 12,
          color: () => (l.selected() ? levelColor(l.selected()!.level) : "$muted"),
        }),
        label({ text: () => l.selected()?.text ?? "", hidden: () => !l.selected() }),
      ),
    ),
  );
}
