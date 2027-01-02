import { ChevronDown } from "lucide-react";
import { Button, ListBox, ListBoxItem, Popover, Select, SelectValue } from "react-aria-components";

interface Props {
  tags: readonly string[];
  tag: string | null;
  onPick(tag: string | null): void;
}

/** Picks a tag, to list only what has it. */
export function TagFilter({ tags, tag, onPick }: Props) {
  // Keys can't be mistaken for a tag called the same.
  const items = [{ id: "all", name: "Any tag" }, ...tags.map((t) => ({ id: `#${t}`, name: t }))];
  return (
    <Select
      aria-label="Show tag"
      className="tag-filter"
      selectedKey={tag === null ? "all" : `#${tag}`}
      onSelectionChange={(id) => onPick(id === null || id === "all" ? null : String(id).slice(1))}
    >
      <Button className="select-button">
        <SelectValue /> <ChevronDown size={14} aria-hidden />
      </Button>
      <Popover>
        <ListBox className="select-list" items={items}>
          {({ name }) => <ListBoxItem>{name}</ListBoxItem>}
        </ListBox>
      </Popover>
    </Select>
  );
}
