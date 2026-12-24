import { X } from "lucide-react";
import { useState } from "react";
import { Button, ComboBox, Input, ListBox, ListBoxItem, Popover, Tag, TagGroup, TagList } from "react-aria-components";
import { parseTags } from "../../../apps/editor/src/tags.ts";

interface Props {
  tags: readonly string[];
  /** Every note's tags, to suggest. */
  known: readonly string[];
  /** Resolves to whether they were saved. */
  onAdd(tags: string[]): Promise<boolean>;
  onRemove(tags: string[]): void;
}

/** A note's tags, to take off, and a field to add more. */
export function NoteTags({ tags, known, onAdd, onRemove }: Props) {
  const [typed, setTyped] = useState("");
  const add = (text: string) => {
    setTyped("");
    const more = parseTags(text).filter((t) => !tags.includes(t));
    if (more.length === 0) return;
    // Back in the field if they couldn't be saved.
    void onAdd(more).then((saved) => saved || setTyped((now) => now || more.join(", ")));
  };
  const suggested = known.filter((t) => !tags.includes(t)).map((t) => ({ id: t }));
  return (
    <div className="note-tags">
      {tags.length > 0 && (
        <TagGroup aria-label="Tags" onRemove={(keys) => onRemove([...keys].map(String))}>
          <TagList className="tag-list">
            {tags.map((t) => (
              <Tag key={t} id={t} textValue={t} className="tag">
                {t}
                <Button slot="remove" aria-label="Remove">
                  <X size={11} aria-hidden />
                </Button>
              </Tag>
            ))}
          </TagList>
        </TagGroup>
      )}
      <ComboBox
        aria-label="Add a tag"
        className="tag-entry"
        allowsCustomValue
        items={suggested}
        inputValue={typed}
        onInputChange={(text) => {
          // A comma ends a tag.
          const end = text.lastIndexOf(",");
          if (end < 0) return setTyped(text.trimStart());
          add(text.slice(0, end));
          setTyped(text.slice(end + 1).trimStart());
        }}
        selectedKey={null}
        onSelectionChange={(key) => key !== null && add(String(key))}
        onBlur={() => add(typed)}
      >
        <Input
          placeholder={tags.length > 0 ? "Add tag" : "Add tags"}
          onKeyDown={(e) => {
            // With a suggestion picked out, Return takes that instead.
            if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
            if (!e.currentTarget.getAttribute("aria-activedescendant")) add(typed);
          }}
        />
        <Popover className="tag-popover">
          <ListBox className="select-list">
            {(t: { id: string }) => <ListBoxItem textValue={t.id}>{t.id}</ListBoxItem>}
          </ListBox>
        </Popover>
      </ComboBox>
    </div>
  );
}
