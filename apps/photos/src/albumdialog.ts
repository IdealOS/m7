// The dialog that names a new album or renames one. It edits a draft; nothing
// is saved until Create or Save.

import { button, countText, dialog, each, hstack, label, textControl, textField, vstack, type UiNode } from "@idealos/sdk";

/** What's being named: a new album of `photos`, or album `id` renamed. */
export type AlbumDraft = { kind: "new"; name: string; photos: string[] } | { kind: "rename"; id: string; name: string };

export interface AlbumDialogProps {
  draft: () => AlbumDraft | null;
  setDraft: (d: AlbumDraft | null) => void;
  save: (d: AlbumDraft) => void;
}

export function albumDialog(props: AlbumDialogProps): UiNode {
  const close = () => props.setDraft(null);
  return dialog(
    { hidden: () => props.draft() === null, onCancel: close, gap: 12, padding: 20, w: 420 },
    // Built afresh each time it opens, so the name starts selected.
    each(
      () => {
        const d = props.draft();
        return d ? [d.kind === "new" ? "new" : d.id] : [];
      },
      (k) => k,
      () => form(props, close),
    ),
  );
}

function form(props: AlbumDialogProps, close: () => void): UiNode {
  const d = () => props.draft();
  const save = () => {
    const now = d();
    if (now && now.name.trim() !== "") props.save({ ...now, name: now.name.trim() });
  };
  const name = textControl();
  setTimeout(() => name.select(0, Array.from(d()?.name ?? "").length), 0);
  const isNew = () => d()?.kind === "new";
  const count = () => {
    const now = d();
    return now?.kind === "new" && now.photos.length > 0
      ? `With the ${now.photos.length === 1 ? "photo" : countText(now.photos.length, "photo", "photos")} picked.`
      : "";
  };
  return vstack(
    { gap: 12 },
    label({ text: () => (isNew() ? "New album" : "Rename album"), size: 18, weight: "bold" }),
    hstack(
      { gap: 10, align: "center" },
      label({ text: "Name", w: 60, color: "$muted" }),
      textField({
        value: () => d()?.name ?? "",
        onChange: (n) => {
          const now = d();
          if (now) props.setDraft({ ...now, name: n });
        },
        onSubmit: save,
        control: name,
        w: 300,
      }),
    ),
    label({ text: count, color: "$muted", size: 13, hidden: () => count() === "" }),
    hstack(
      { gap: 8, justify: "end", padding: [8, 0, 0, 0] },
      button({ label: "Cancel", onClick: close }),
      button({ label: () => (isNew() ? "Create" : "Save"), class: "primary", onClick: save }),
    ),
  );
}
