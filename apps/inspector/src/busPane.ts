// The Bus tab: the messages the chosen window's app sends (→) and gets (←), one
// a row (time, peer, what, outcome, time to answer, size), newest at the bottom
// and kept in view until Pause. Choosing a row shows its body below.

import {
  checkbox,
  button,
  countText,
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
import { arrow, detail, latency, outcome, rowColor, size, what } from "./bus.ts";
import type { BusStore } from "./busStore.ts";
import { clock } from "./logs.ts";

const ROW = 24;

/** `reason()` says why there's no traffic to show, or "" when there may be. */
export function busPane(b: BusStore, reason: () => string, search: TextControl): UiNode {
  const row = (i: number) => b.shown()[i];
  const list = listControl();
  // Keep the newest message in view as more arrive, unless paused.
  effect(() => {
    const n = b.shown().length;
    if (n > 0 && !untrack(b.paused)) list.scrollTo(n - 1);
  });
  const empty = () => {
    const why = reason() || b.error();
    if (why) return why;
    if (!b.any()) return "No messages yet. They show here as the app sends and gets them.";
    return b.shown().length === 0 ? "No messages match." : "";
  };
  return vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: [6, 10], align: "center", hidden: () => reason() !== "" },
      select({ icon: "filter", options: b.peers, value: b.peer, onChange: b.setPeer, w: 200 }),
      textField({ search: true, control: search, value: b.search, placeholder: "Search", onChange: b.setSearch, grow: 1 }),
      checkbox({ label: "Pause", checked: b.paused, onChange: b.setPaused }),
      button({ icon: "ban", label: "Clear", onClick: b.clear }),
    ),
    hstack(
      { padding: [0, 10], hidden: () => b.missed() === 0 },
      label({ text: () => `${countText(b.missed(), "message", "messages")} went by while paused.`, size: 12, color: "$muted" }),
    ),
    vstack(
      { padding: 16, hidden: () => empty() === "" },
      label({ text: empty, color: () => (b.error() && !reason() ? "$danger" : "$muted") }),
    ),
    split(
      { vertical: true, ratio: 0.65, grow: 1, hidden: () => empty() !== "" },
      virtualList(
        {
          count: () => b.shown().length,
          rowHeight: ROW,
          selectable: "single",
          control: list,
          grow: 1,
          selected: () => {
            const i = b.shown().findIndex((r) => r.seq === b.selected()?.seq);
            return i < 0 ? [] : [i];
          },
          onSelectionChange: (picked) => b.select(row(picked[0])?.seq),
        },
        (i) => {
          const color = () => {
            const r = row(i);
            return r ? rowColor(r) : "$text";
          };
          return hstack(
            { gap: 8, align: "center", padding: [0, 10] },
            label({ text: () => clock(row(i)?.at_ms ?? 0), w: 92, size: 12, color: "$muted" }),
            label({ text: () => (row(i) ? arrow(row(i)!) : ""), w: 14, color }),
            label({ text: () => row(i)?.peer ?? "", w: 150, truncate: true, color }),
            label({ text: () => (row(i) ? what(row(i)!) : ""), truncate: true, grow: 1, color }),
            label({ text: () => (row(i) ? outcome(row(i)!) : ""), w: 110, size: 12, truncate: true, color }),
            label({ text: () => latency(row(i)?.latency_ms), w: 64, size: 12, color: "$muted" }),
            label({ text: () => size(row(i)?.bytes ?? 0), w: 64, size: 12, color: "$muted" }),
          );
        },
      ),
      scroll(
        { grow: 1, padding: [8, 12], gap: 4 },
        label({
          text: () => {
            const r = b.selected();
            return r ? `${arrow(r)} ${what(r)} · ${clock(r.at_ms)}` : "Choose a message to see its body.";
          },
          size: 12,
          color: () => {
            const r = b.selected();
            return r ? rowColor(r) : "$muted";
          },
        }),
        label({ text: () => (b.selected() ? detail(b.selected()!) : ""), hidden: () => !b.selected() }),
      ),
    ),
  );
}
