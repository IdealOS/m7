// A Markdown note's tasks (`- [ ] milk`) as checkboxes: a click checks one, and
// Mod-Shift-U the selected lines', as in the device's text areas
// (crates/compositor/src/textedit.rs, `toggle_tasks`).

import { syntaxTree } from "@codemirror/language";
import { EditorSelection, Prec } from "@codemirror/state";
import type { ChangeSpec, Extension, Line } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin, WidgetType, keymap } from "@codemirror/view";
import type { Command, DecorationSet, ViewUpdate } from "@codemirror/view";

const TASK = /^(\s*(?:[-*+]|\d{1,9}[.)]) )\[([ xX])\] /;
const ITEM = /^\s*(?:[-*+]|\d{1,9}[.)]) /;

class Checkbox extends WidgetType {
  constructor(readonly checked: boolean) {
    super();
  }
  override eq(other: Checkbox) {
    return other.checked === this.checked;
  }
  override toDOM() {
    const box = document.createElement("span");
    box.className = "note-task";
    box.setAttribute("role", "checkbox");
    box.setAttribute("aria-checked", String(this.checked));
    return box;
  }
  override ignoreEvent() {
    return false;
  }
}

/** The boxes of the tasks on screen, each in place of its `- [ ]`, or of the `[ ]`
 * after a number. */
function boxes(view: EditorView): DecorationSet {
  const found: { from: number; to: number; checked: boolean }[] = [];
  for (const { from, to } of view.visibleRanges) {
    syntaxTree(view.state).iterate({
      from,
      to,
      enter: (node) => {
        if (node.name !== "TaskMarker") return;
        const line = view.state.doc.lineAt(node.from);
        const task = TASK.exec(line.text);
        if (!task || line.from + task[1].length !== node.from) return;
        const numbered = /\d/.test(task[1]);
        const start = numbered ? node.from : line.from + task[1].search(/\S/);
        found.push({ from: start, to: node.to, checked: task[2] !== " " });
      },
    });
  }
  return Decoration.set(
    found.map((f) => Decoration.replace({ widget: new Checkbox(f.checked) }).range(f.from, f.to)),
    true,
  );
}

const checkboxes = ViewPlugin.fromClass(
  class {
    boxes: DecorationSet;
    constructor(view: EditorView) {
      this.boxes = boxes(view);
    }
    update(u: ViewUpdate) {
      if (u.docChanged || u.viewportChanged || syntaxTree(u.startState) !== syntaxTree(u.state)) {
        this.boxes = boxes(u.view);
      }
    }
  },
  {
    decorations: (p) => p.boxes,
    // The caret steps over a box, and Backspace takes it whole.
    provide: (p) => EditorView.atomicRanges.of((view) => view.plugin(p)?.boxes ?? Decoration.none),
  },
);

/** Where `line`'s mark is, between its brackets. */
const markOf = (line: Line, task: RegExpExecArray) => line.from + task[1].length + 1;

/** Check the selected lines' tasks, or uncheck them if all are checked; where there
 * are none, make the lines tasks. */
export const toggleTasks: Command = (view) => {
  const { state } = view;
  if (state.readOnly) return false;
  const { from, to } = state.selection.main;
  const first = state.doc.lineAt(from).number;
  const end = state.doc.lineAt(to);
  // A selection that ends at a line's start doesn't have that line in it.
  const last = to > from && to === end.from ? end.number - 1 : end.number;
  const lines = Array.from({ length: last - first + 1 }, (_, i) => state.doc.line(first + i));
  const tasks = lines.flatMap((line) => {
    const task = TASK.exec(line.text);
    return task ? [{ at: markOf(line, task), checked: task[2] !== " " }] : [];
  });
  const changes: ChangeSpec[] = [];
  if (tasks.length > 0) {
    const check = tasks.some((t) => !t.checked);
    for (const t of tasks) {
      if (t.checked !== check) changes.push({ from: t.at, to: t.at + 1, insert: check ? "x" : " " });
    }
  } else {
    for (const line of lines) {
      if (lines.length > 1 && line.text.trim() === "") continue;
      const item = ITEM.exec(line.text);
      const at = line.from + (item ? item[0].length : line.text.length - line.text.trimStart().length);
      changes.push({ from: at, insert: item ? "[ ] " : "- [ ] " });
    }
  }
  if (changes.length === 0) return true;
  const set = state.changes(changes);
  const { anchor, head } = state.selection.main;
  view.dispatch({
    changes: set,
    selection: EditorSelection.single(set.mapPos(anchor, 1), set.mapPos(head, 1)),
    userEvent: "input",
    scrollIntoView: true,
  });
  return true;
};

const press = EditorView.domEventHandlers({
  mousedown: (event, view) => {
    const box = event.target instanceof Element ? event.target.closest(".note-task") : null;
    if (!box || event.button !== 0) return false;
    // The focus and the caret stay where they are.
    event.preventDefault();
    const line = view.state.doc.lineAt(view.posAtDOM(box));
    const task = TASK.exec(line.text);
    if (!task || view.state.readOnly) return true;
    const at = markOf(line, task);
    view.dispatch({
      changes: { from: at, to: at + 1, insert: task[2] === " " ? "x" : " " },
      userEvent: "input",
    });
    return true;
  },
});

export const noteTasks: Extension = [
  checkboxes,
  press,
  Prec.high(keymap.of([{ key: "Mod-Shift-u", run: toggleTasks, preventDefault: true }])),
];
