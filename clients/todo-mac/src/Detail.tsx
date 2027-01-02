import { ChevronLeft, Trash2, X } from "lucide-react";
import { useRef, useState } from "react";
import type { CSSProperties, ReactNode } from "react";
import {
  Button,
  Input,
  Label,
  ListBox,
  ListBoxItem,
  Popover,
  Select,
  SelectValue,
  TextArea,
  TextField,
} from "react-aria-components";
import type { Key } from "react-aria-components";
import { byOrder, dayText, movedTo, parseDay, scheduled, tagsFrom, unfiled } from "../../../apps/todo/src/todo.ts";
import type { Day, Patch, Project, Todo } from "../../../apps/todo/src/todo.ts";
import type { Texts } from "./backend.ts";
import { DayPicker } from "./DayPicker.tsx";
import { DoneBox } from "./DoneBox.tsx";
import { charsOf, displayed, retyped } from "./merge.ts";
import { NoteTags } from "./NoteTags.tsx";
import { PanelResizer } from "./PanelResizer.tsx";
import { usePanelWidth } from "./stored.ts";

interface FieldProps {
  label: string;
  value: string;
  multiline?: boolean;
  /** One line of text, shown on as many as it needs. Enter saves it, as in any other. */
  wraps?: boolean;
  placeholder?: string;
  /** Another way to fill it in, in the field. It clears what was typed. */
  picker?(clear: () => void): ReactNode;
  /** Saves the text, typed where `base` was: a message to show if it isn't understood. */
  onCommit(text: string, base: string): string | null;
}

/** A text field kept as typed until it's left or Enter is pressed, then saved. */
function Field({ label, value, multiline, wraps, placeholder, picker, onCommit }: FieldProps) {
  const [draft, setDraft] = useState<string | null>(null);
  // The value when typing started. Sync may change it before the draft is saved.
  const [base, setBase] = useState(value);
  const [problem, setProblem] = useState<string | null>(null);
  const commit = () => {
    if (draft === null || draft === value || draft === displayed(charsOf(base))) return setDraft(null);
    const why = onCommit(retyped(charsOf(base), draft).join(""), base);
    setProblem(why ?? null);
    if (!why) setDraft(null);
  };
  const clear = () => {
    setDraft(null);
    setProblem(null);
  };
  return (
    <TextField
      className="field"
      value={draft ?? value}
      onChange={(text) => {
        if (draft === null) setBase(value);
        // Lines pasted into one become one.
        setDraft(wraps ? text.replace(/\s*[\r\n]+\s*/g, " ") : text);
      }}
      onBlur={commit}
      isInvalid={problem !== null}
    >
      <Label>{label}</Label>
      {multiline ? (
        <TextArea placeholder={placeholder} rows={5} />
      ) : wraps ? (
        <TextArea
          className="wrapping"
          placeholder={placeholder}
          rows={1}
          enterKeyHint="done"
          onKeyDown={(e) => {
            // Enter that picks what an input method offers isn't for the field.
            if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
            e.preventDefault();
            commit();
          }}
        />
      ) : (
        <div className="field-line">
          <Input placeholder={placeholder} onKeyDown={(e) => e.key === "Enter" && commit()} />
          {picker?.(clear)}
        </div>
      )}
      {problem && <p className="field-problem">{problem}</p>}
    </TextField>
  );
}

interface Props {
  todo: Todo;
  projects: Project[];
  today: Day;
  /** Every to-do's tags, to suggest. */
  knownTags: readonly string[];
  /** On a phone, the list this covers, to go back to. */
  backTo?: string;
  /** Texts in the patch that were typed in place of others give those in `base`. */
  onChange(patch: Patch, base?: Texts): Promise<boolean>;
  onDone(done: boolean): void;
  onDelete(): void;
  onClose(): void;
}

const NO_PROJECT = "none";

/** A save that always succeeds. */
const saving = (f: (text: string, base: string) => void) => (text: string, base: string) => {
  f(text, base);
  return null;
};

/** The selected to-do, to edit: title, notes, tags, day, deadline, project. */
export function Detail({ todo, projects, today, knownTags, backTo, onChange, onDone, onDelete, onClose }: Props) {
  const day = (text: string, someday: boolean, set: (d: Day | "someday" | null) => void) => {
    const d = parseDay(text, today, someday);
    if (d === undefined) return `Not a day I know: try "tomorrow", "fri" or "4 jan".`;
    set(d);
    return null;
  };
  const whenText = todo.when ? dayText(todo.when, today) : todo.start === "someday" ? "Someday" : "";
  const open = byOrder(projects.filter((p) => p.completed === null || p.id === todo.project));
  const setProject = (k: Key | null) => {
    const patch =
      k === NO_PROJECT || k === null
        ? unfiled(todo)
        : movedTo(todo, { kind: "project", id: String(k) }, today, Date.now());
    if (patch) void onChange(patch);
  };
  // Leaving a field saves it, and a tap on the button may not do that by itself.
  const close = () => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    onClose();
  };
  const panel = useRef<HTMLElement>(null);
  const [width, setWidth] = usePanelWidth("todo");
  const style = width === null ? undefined : ({ "--panel-width": `${width}px` } as CSSProperties);
  const body = (
    <aside className="detail" aria-label="To-do" ref={panel} style={style}>
      <div className="detail-bar">
        {backTo !== undefined && (
          <Button className="back-button" onPress={close}>
            <ChevronLeft size={22} aria-hidden /> {backTo}
          </Button>
        )}
        <DoneBox className="detail-done" isDone={todo.completed !== null} onChange={onDone}>
          Done
        </DoneBox>
        {backTo === undefined && (
          <Button className="icon-button" aria-label="Close" onPress={close}>
            <X size={16} aria-hidden />
          </Button>
        )}
      </div>
      <Field
        label="Title"
        value={todo.title}
        wraps
        placeholder="New To-Do"
        onCommit={saving((title, base) => void onChange({ title }, { title: base }))}
      />
      <Field
        label="Notes"
        value={todo.notes}
        multiline
        onCommit={saving((notes, base) => void onChange({ notes }, { notes: base }))}
      />
      <div className="field">
        <span className="field-name">Tags</span>
        <NoteTags
          tags={todo.tags}
          known={knownTags}
          parse={tagsFrom}
          onAdd={(more) => onChange({ tags: tagsFrom([...todo.tags, ...more].join(",")) })}
          onRemove={(gone) => void onChange({ tags: todo.tags.filter((t) => !gone.includes(t)) })}
        />
      </div>
      <Field
        label="When"
        value={whenText}
        placeholder="today, tomorrow, fri, someday"
        picker={(clear) => (
          <DayPicker
            day={todo.when ?? (todo.start === "someday" ? "someday" : null)}
            today={today}
            onPick={(d) => {
              clear();
              void onChange(scheduled(todo, d));
            }}
          />
        )}
        onCommit={(t) => day(t, true, (d) => void onChange(scheduled(todo, d)))}
      />
      <Field
        label="Deadline"
        value={todo.deadline ?? ""}
        placeholder="none"
        onCommit={(t) => day(t, false, (d) => void onChange({ deadline: d === "someday" ? null : d }))}
      />
      <Select className="field" selectedKey={todo.project ?? NO_PROJECT} onSelectionChange={setProject}>
        <Label>Project</Label>
        <Button className="select-button">
          <SelectValue />
        </Button>
        <Popover>
          <ListBox className="select-list">
            <ListBoxItem id={NO_PROJECT}>None</ListBoxItem>
            {open.map((p) => (
              <ListBoxItem key={p.id} id={p.id}>
                {p.title || "New Project"}
              </ListBoxItem>
            ))}
          </ListBox>
        </Popover>
      </Select>
      <Button className="danger-button" onPress={onDelete}>
        <Trash2 size={16} aria-hidden /> Delete To-Do
      </Button>
    </aside>
  );
  // A phone's fills the screen.
  if (backTo !== undefined) return body;
  return (
    <>
      <PanelResizer name="the to-do" panel={panel} width={width} onResize={setWidth} />
      {body}
    </>
  );
}
