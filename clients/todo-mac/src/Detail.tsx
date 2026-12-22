import { ChevronLeft, Trash2, X } from "lucide-react";
import { useState } from "react";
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

interface FieldProps {
  label: string;
  value: string;
  multiline?: boolean;
  placeholder?: string;
  /** Saves the text: a message to show if it isn't understood. */
  onCommit(text: string): string | null;
}

/** A text field kept as typed until it's left or Enter is pressed, then saved. */
function Field({ label, value, multiline, placeholder, onCommit }: FieldProps) {
  const [draft, setDraft] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const commit = () => {
    if (draft === null || draft === value) return setDraft(null);
    const why = onCommit(draft);
    setProblem(why ?? null);
    if (!why) setDraft(null);
  };
  return (
    <TextField
      className="field"
      value={draft ?? value}
      onChange={setDraft}
      onBlur={commit}
      isInvalid={problem !== null}
    >
      <Label>{label}</Label>
      {multiline ? (
        <TextArea placeholder={placeholder} rows={5} />
      ) : (
        <Input placeholder={placeholder} onKeyDown={(e) => e.key === "Enter" && commit()} />
      )}
      {problem && <p className="field-problem">{problem}</p>}
    </TextField>
  );
}

interface Props {
  todo: Todo;
  projects: Project[];
  today: Day;
  /** On a phone, the list this covers, to go back to. */
  backTo?: string;
  onChange(patch: Patch): void;
  onDelete(): void;
  onClose(): void;
}

const NO_PROJECT = "none";

/** A save that always succeeds. */
const saving = (f: (text: string) => void) => (text: string) => {
  f(text);
  return null;
};

/** The selected to-do, to edit: title, notes, day, deadline, project, tags. */
export function Detail({ todo, projects, today, backTo, onChange, onDelete, onClose }: Props) {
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
    if (patch) onChange(patch);
  };
  // Leaving a field saves it, and a tap on the button may not do that by itself.
  const close = () => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    onClose();
  };
  return (
    <aside className="detail" aria-label="To-do">
      <div className="detail-bar">
        {backTo === undefined ? (
          <Button className="icon-button" aria-label="Close" onPress={close}>
            <X size={16} aria-hidden />
          </Button>
        ) : (
          <Button className="back-button" onPress={close}>
            <ChevronLeft size={22} aria-hidden /> {backTo}
          </Button>
        )}
      </div>
      <Field
        label="Title"
        value={todo.title}
        placeholder="New To-Do"
        onCommit={saving((title) => onChange({ title }))}
      />
      <Field label="Notes" value={todo.notes} multiline onCommit={saving((notes) => onChange({ notes }))} />
      <Field
        label="When"
        value={whenText}
        placeholder="today, tomorrow, fri, someday"
        onCommit={(t) => day(t, true, (d) => onChange(scheduled(todo, d)))}
      />
      <Field
        label="Deadline"
        value={todo.deadline ?? ""}
        placeholder="none"
        onCommit={(t) => day(t, false, (d) => onChange({ deadline: d === "someday" ? null : d }))}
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
      <Field
        label="Tags"
        value={todo.tags.join(", ")}
        placeholder="errand, home"
        onCommit={saving((t) => onChange({ tags: tagsFrom(t) }))}
      />
      <Button className="danger-button" onPress={onDelete}>
        <Trash2 size={16} aria-hidden /> Delete To-Do
      </Button>
    </aside>
  );
}
