import { history, historyKeymap, indentLess, indentMore, insertNewline, standardKeymap } from "@codemirror/commands";
import { Annotation, Compartment, EditorSelection, EditorState, Transaction } from "@codemirror/state";
import { insertNewlineContinueMarkupCommand } from "@codemirror/lang-markdown";
import { indentUnit } from "@codemirror/language";
import { EditorView, keymap, placeholder } from "@codemirror/view";
import type { Command } from "@codemirror/view";
import { useLayoutEffect, useRef } from "react";
import { guessIndent, indentUnit as unitOf } from "../../../apps/editor/src/code.ts";
import { isCode } from "../../../apps/editor/src/library.ts";
import type { Format } from "../../../apps/editor/src/library.ts";
import { changes, charsOf } from "./merge.ts";

import type { NoteText } from "./noteText.ts";
import { noteEmoji } from "./noteEmoji.ts";
import { noteStyle } from "./noteStyle.ts";
import { noteTasks } from "./noteTasks.ts";

/** Marks a change that came from the note's text, which has it already. */
const fromText = Annotation.define<boolean>();

/** Show what `text` has now, as when a change synced in. The caret stays by its text,
 * and undo leaves the change alone: it isn't one made here. */
function show(view: EditorView, text: NoteText) {
  const { value, selection } = text.shown();
  const now = view.state.doc.toString();
  if (value === now) return;
  const old = charsOf(now);
  const units = [0];
  for (const c of old) units.push(units[units.length - 1] + c.length);
  const edits = changes(old, charsOf(value)).map((h) => ({
    from: units[h.at],
    to: units[h.at + h.del],
    insert: h.insert.join(""),
  }));
  const { anchor, head } = view.state.selection.main;
  const [start, end] = selection ?? [0, 0];
  view.dispatch({
    changes: edits,
    selection: selection
      ? anchor > head
        ? EditorSelection.single(end, start)
        : EditorSelection.single(start, end)
      : undefined,
    annotations: [fromText.of(true), Transaction.addToHistory.of(false)],
  });
}

/** A line of a list, whose place in it is how far in it starts. */
const ITEM = /^\s*(?:[-*+]|\d{1,9}[.)])\s/;

/** Tab: a list's item, or the selected lines, go a level in. Elsewhere it's space at the caret. */
const indent: Command = (view) => {
  const { state } = view;
  const { main } = state.selection;
  if (!main.empty || ITEM.test(state.doc.lineAt(main.head).text)) return indentMore(view);
  view.dispatch(state.replaceSelection(state.facet(indentUnit)), { scrollIntoView: true, userEvent: "input" });
  return true;
};

/** Return in a list starts its next item, of the same kind: a box to check, unchecked, or
 * the next number. In an item with nothing in it, it ends the list, or goes a level out. */
const nextItem = keymap.of([{ key: "Enter", run: insertNewlineContinueMarkupCommand({ nonTightLists: false }) }]);

interface Props {
  text: NoteText;
  format: Format;
  /** It's there, but another view of the note is showing. */
  hidden?: boolean;
}

/** A note's text, to edit, styled as its format says. */
export function NoteBody({ text, format, hidden }: Props) {
  const parent = useRef<HTMLDivElement>(null);
  const editor = useRef<{ view: EditorView; style: Compartment } | null>(null);
  useLayoutEffect(() => {
    if (!parent.current) return;
    const style = new Compartment();
    let composing = false;
    const compose = (on: boolean) => {
      composing = on;
      text.composing(on);
    };
    const view = new EditorView({
      parent: parent.current,
      state: EditorState.create({
        doc: text.shown().value,
        extensions: [
          style.of([]),
          history(),
          // Return only ends the line, but for a Markdown note's lists. After Escape, Tab goes on to the next control, as it
          // does everywhere else: CodeMirror sees to that.
          keymap.of([
            { key: "Enter", run: insertNewline, shift: insertNewline },
            { key: "Tab", run: indent, shift: indentLess },
            ...historyKeymap,
            ...standardKeymap,
          ]),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of({ "aria-label": "Text", spellcheck: "true" }),
          placeholder("Write something"),
          EditorView.updateListener.of((u) => {
            const mine = u.transactions.some((tr) => tr.docChanged && !tr.annotation(fromText));
            if (mine) text.typed(u.state.doc.toString());
          }),
          EditorView.domEventHandlers({
            compositionstart: () => compose(true),
            // The composed text itself may come just after this event.
            compositionend: () => void setTimeout(() => compose(false)),
          }),
        ],
      }),
    });
    editor.current = { view, style };
    const unwatch = text.watchSelection(() => {
      const { from, to } = view.state.selection.main;
      return view.hasFocus ? [from, to] : null;
    });
    const unsubscribe = text.subscribe(() => show(view, text));
    return () => {
      unsubscribe();
      unwatch();
      view.destroy();
      editor.current = null;
      if (composing) text.composing(false);
    };
  }, [text]);
  useLayoutEffect(() => {
    const e = editor.current;
    e?.view.dispatch({
      effects: e.style.reconfigure([
        noteStyle(format),
        indentUnit.of(unitOf(guessIndent(text.shown().value, format))),
        format === "markdown" ? [noteTasks, nextItem] : [],
        isCode(format) ? [] : noteEmoji,
      ]),
    });
  }, [text, format]);
  return <div className="note-body" ref={parent} hidden={hidden} />;
}
