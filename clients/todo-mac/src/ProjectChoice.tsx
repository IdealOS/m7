import { ChevronDown, FolderClosed } from "lucide-react";
import { Button, ListBox, ListBoxItem, Popover, Select, SelectValue } from "react-aria-components";
import { byOrder } from "../../../apps/todo/src/todo.ts";
import type { Project } from "../../../apps/todo/src/todo.ts";

interface Props {
  /** The project it's in, which may not be one of `projects`: to-dos may not sync here. */
  project: string | null;
  projects: readonly Project[];
  onPick(project: string | null): void;
}

const NONE = "none";

/** The project a note is in, to change. */
export function ProjectChoice({ project, projects, onPick }: Props) {
  const current = projects.some((p) => p.id === project) ? project : null;
  const open = byOrder(projects.filter((p) => p.completed === null || p.id === current));
  if (open.length === 0) return null;
  return (
    <Select
      aria-label="Project"
      className="note-project"
      selectedKey={current ?? NONE}
      onSelectionChange={(k) => {
        const picked = k === null || k === NONE ? null : String(k);
        if (picked !== current) onPick(picked);
      }}
    >
      <Button className="select-button">
        <FolderClosed size={14} aria-hidden /> <SelectValue /> <ChevronDown size={14} aria-hidden />
      </Button>
      <Popover>
        <ListBox className="select-list">
          <ListBoxItem id={NONE}>No project</ListBoxItem>
          {open.map((p) => (
            <ListBoxItem key={p.id} id={p.id}>
              {p.title || "New Project"}
            </ListBoxItem>
          ))}
        </ListBox>
      </Popover>
    </Select>
  );
}
