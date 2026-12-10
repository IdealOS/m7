// {{NAME}}: a list of documents you can add to and delete from, kept in the
// database. The list is a live query, so it follows changes made anywhere (in
// another window, or with `osctl db create {{TYPE}} '{"title": "Hi"}'`). The
// sort order is a stored setting, so it lasts between runs.

import {
  button,
  db,
  each,
  hstack,
  label,
  listStatus,
  memo,
  openWindow,
  scroll,
  select,
  signal,
  stored,
  textField,
  toolbar,
  vstack,
} from "@idealos/sdk";
import { SORTS, sortFrom, sorted, titleOf, TYPE } from "./items.ts";
import style from "./style.css";

const items = db.live({ type: TYPE });

const win = await openWindow({ title: "{{NAME}}", width: 420, height: 480, style }, () => {
  const sort = stored("{{ID}}.sort", sortFrom);
  const shown = memo(() => sorted(items(), sort.value()));
  const [draft, setDraft] = signal("");

  const add = () => {
    const title = draft().trim();
    if (title === "") return;
    setDraft("");
    db.put(TYPE, { title }).catch((e: Error) => console.error(`couldn't add ${title}: ${e.message}`));
  };

  return vstack(
    { grow: 1 },
    toolbar(
      { padding: 8, gap: 8 },
      textField({ value: draft, placeholder: "New item", grow: 1, onChange: setDraft, onSubmit: add }),
      button({ label: "Add", class: "primary", onClick: add }),
      select({ options: SORTS, value: () => sort.value(), onChange: (v) => sort.save(sortFrom(v)) }),
    ),
    listStatus({
      padding: 12,
      loading: items.loading,
      // "" hides it: only an empty list says so.
      empty: () => (shown().length > 0 ? "" : "Nothing yet. Add something above."),
    }),
    scroll(
      { grow: 1 },
      each(
        shown,
        (doc) => doc.id,
        (doc) =>
          hstack(
            { padding: [6, 12], gap: 8, align: "center", class: "row" },
            label({ text: () => titleOf(doc()), grow: 1, truncate: true }),
            button({ icon: "trash-2", onClick: () => void db.remove(doc().id) }),
          ),
      ),
    ),
  );
});

await win.closed;
items.close();
