// The label picker: "Label as" puts labels on a conversation or takes them off
// (several, then Done), "Move to" puts one on and takes the conversation out of
// the Inbox. A search narrows the list, since an account can have many labels
// (a menu of dozens wouldn't fit the screen); Enter takes the first match.

import { button, dialog, each, hstack, icon, label, memo, signal, textControl, textField, virtualList, vstack, type UiNode } from "@idealos/sdk";
import { matchingLabels, type Mailbox, type Thread } from "./mail.ts";

/** What the picker is for, and which conversation. */
export interface Picking {
  mode: "label" | "move";
  thread: Thread;
}

export interface PickerProps {
  picking: () => Picking | null;
  setPicking: (p: Picking | null) => void;
  /** The user's labels. */
  labels: () => Mailbox[];
  /** The conversation as it is now (its labels change as they're toggled). */
  current: (id: string) => Thread | undefined;
  /** Toggle label \`id\` on the conversation ("Label as"). */
  toggle: (t: Thread, id: string) => void;
  /** Move the conversation to label \`id\` ("Move to"). */
  move: (t: Thread, id: string) => void;
}

const ROW = 30;

export function labelPicker(props: PickerProps): UiNode {
  const close = () => props.setPicking(null);
  return dialog(
    { hidden: () => props.picking() === null, onCancel: close, gap: 10, padding: 18, w: 380, h: 460 },
    // Built afresh each time it opens, with an empty search.
    each(
      () => {
        const p = props.picking();
        return p ? [`${p.mode}:${p.thread.id}`] : [];
      },
      (k) => k,
      () => picker(props, close),
      { grow: 1 },
    ),
  );
}

function picker(props: PickerProps, close: () => void): UiNode {
  const [search, setSearch] = signal("");
  const shown = memo(() => matchingLabels(props.labels(), search()));
  const p = () => props.picking();
  const thread = () => {
    const now = p();
    return now ? (props.current(now.thread.id) ?? now.thread) : undefined;
  };
  const choose = (l: Mailbox | undefined) => {
    const now = p();
    const t = thread();
    if (!now || !t || !l?.label) return;
    if (now.mode === "move") {
      close();
      props.move(t, l.label);
    } else props.toggle(t, l.label);
  };
  const field = textControl();
  setTimeout(() => field.focus(), 0);
  const row = (i: number) => {
    const l = () => shown()[i];
    const on = () => {
      const t = thread();
      const id = l()?.label;
      return !!t && !!id && t.labels.includes(id);
    };
    return hstack(
      { gap: 10, align: "center", padding: [0, 8], hidden: () => l() === undefined },
      vstack({ w: 16 }, icon({ name: "check", color: "$accent", hidden: () => p()?.mode !== "label" || !on() })),
      icon({ name: "tag", color: "$muted" }),
      label({ text: () => l()?.name ?? "", truncate: true, grow: 1 }),
    );
  };
  return vstack(
    { gap: 10, grow: 1 },
    label({ text: () => (p()?.mode === "move" ? "Move to" : "Label as"), size: 18, weight: "bold" }),
    textField({ search: true, control: field, placeholder: "Search labels", value: search, onChange: setSearch, onSubmit: () => choose(shown()[0]) }),
    label({ text: "No label matches.", color: "$muted", hidden: () => shown().length > 0 }),
    virtualList(
      {
        count: () => shown().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => [],
        onSelectionChange: (rows) => choose(shown()[rows[0]]),
      },
      row,
    ),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: () => (p()?.mode === "move" ? "Cancel" : "Done"), onClick: close }),
    ),
  );
}
