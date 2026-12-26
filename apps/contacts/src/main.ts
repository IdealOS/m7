// Contacts: the Google account's contacts, which maild keeps in sync, read
// from and written to the database.
//
// The contacts down the left (sorted by family name, searchable, live), the one
// chosen on the right as a card, which Edit turns into a form. The app needs
// only the database: saving changes the Contact document and marks it pending,
// and maild writes it to Google (a new one is made there, a deleted one deleted).
// A contact waiting for that shows a sync icon; one Google refused says why.

import style from "./style.css";
import {
  button,
  datePicker,
  db,
  dialog,
  each,
  findAction,
  hstack,
  icon,
  label,
  listStatus,
  memo,
  onCleanup,
  opens,
  openWindow,
  scroll,
  signal,
  split,
  textArea,
  textControl,
  textField,
  virtualList,
  vstack,
  type AppAction,
  type UiNode,
} from "@idealos/sdk";
import {
  ADDRESS_FIELDS,
  addEntry,
  birthdayText,
  contactOf,
  dataOf,
  draftOf,
  emptyDraft,
  hasParts,
  initials,
  KINDS,
  listed,
  mapLink,
  parseBirthday,
  removeEntry,
  setAddressPart,
  serviceText,
  setEntry,
  splitAddress,
  subtitle,
  syncServices,
  syncText,
  workText,
  withoutNulls,
  type Address,
  type Contact,
  type Draft,
  type Kind,
} from "./contacts.ts";

/** A contact's row: two lines and its initials. */
const ROW = 54;

/** A sync chip's colour: the accent when synced, muted while waiting, red when refused. */
const chipColor = (state: "synced" | "pending" | "error") => (state === "error" ? "$danger" : state === "pending" ? "$muted" : "$accent");

/** Initials in a circle, `size` across (`min_w` too, or a long name or company
 * beside it squeezes it). */
function avatar(text: () => string, size: number): UiNode {
  return vstack(
    { class: "avatar", w: size, h: size, min_w: size, align: "center", justify: "center" },
    label({ text, size: Math.round(size * 0.38), weight: "bold", class: "avatar-text" }),
  );
}

/** What the window does by name, set once it's built: a function, so it
 * follows what's shown. */
let actions = (): AppAction[] => [];

await openWindow({
  title: "Contacts",
  width: 980,
  height: 680,
  style,
  menu: [{ action: "new-document" }, { action: "find" }, { action: "contacts.edit" }, { action: "delete" }],
  actions: () => actions(),
}, () => {
  const contactDocs = db.live({ type: "Contact", limit: 10_000 });
  const accountDocs = db.live({ type: "MailAccount", limit: 1 });
  onCleanup(() => {
    contactDocs.close();
    accountDocs.close();
  });

  const [search, setSearch] = signal("");
  const [openId, setOpenId] = signal<string | null>(null);
  /** The contact being edited (no id: a new one) and its draft. */
  const [editing, setEditing] = signal<{ id: string | null; draft: Draft } | null>(null);
  const [problem, setProblem] = signal("");
  const [confirming, setConfirming] = signal(false);
  const [now, setNow] = signal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(clock));

  const birthdayPicker = datePicker({ title: "Birthday", allowNoYear: true, clearable: true });

  const all = memo(() => contactDocs().map(contactOf));
  const shown = memo(() => listed(all(), search()));
  const opened = (): Contact | null => all().find((c) => c.id === openId() && !c.deleted) ?? null;

  const startNew = () => {
    setProblem("");
    setEditing({ id: null, draft: emptyDraft() });
  };
  const startEdit = () => {
    const c = opened();
    if (!c) return;
    setProblem("");
    setEditing({ id: c.id, draft: draftOf(c) });
  };
  const change = (f: (d: Draft) => Draft) => setEditing((e) => (e ? { ...e, draft: f(e.draft) } : e));
  const cancel = () => {
    setEditing(null);
    setProblem("");
  };
  const save = async () => {
    const e = editing();
    if (!e) return;
    const ready = dataOf(e.draft);
    if ("problem" in ready) return setProblem(ready.problem);
    try {
      if (e.id) {
        await db.update(e.id, ready.data);
        setOpenId(e.id);
      } else {
        const made = await db.put("Contact", withoutNulls(ready.data));
        setOpenId(made.id);
      }
      cancel();
    } catch (err) {
      setProblem(`Couldn't save it: ${(err as Error).message}`);
    }
  };
  /** Delete the open contact (maild deletes it at Google too), opening the next. */
  const remove = async () => {
    setConfirming(false);
    const c = opened();
    if (!c) return;
    const list = shown();
    const i = list.findIndex((x) => x.id === c.id);
    const next = list[i + 1] ?? list[i - 1];
    try {
      await db.update(c.id, { deleted: true, pending: true });
      setOpenId(next && next.id !== c.id ? next.id : null);
    } catch (err) {
      setProblem(`Couldn't delete it: ${(err as Error).message}`);
    }
  };

  const searchField = textControl();
  // Not while a contact is being edited, so a key can't throw away what's typed.
  const canChange = () => opened() !== null && editing() === null;
  actions = (): AppAction[] => [
    { id: "new-document", label: "New Contact", enabled: editing() === null, run: startNew },
    { id: "contacts.edit", label: "Edit Contact", enabled: canChange(), run: startEdit },
    { id: "save", enabled: editing() !== null, run: () => void save() },
    { id: "delete", label: "Delete Contact…", enabled: canChange(), run: () => setConfirming(true) },
    findAction(searchField, "Find Contact"),
  ];

  // --- The list ------------------------------------------------------------------

  const row = (i: number) => {
    const c = () => shown()[i];
    return hstack(
      { gap: 10, align: "center", padding: [0, 12], hidden: () => c() === undefined },
      avatar(() => (c() ? initials(c()!) : ""), 34),
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => c()?.name ?? "", weight: "bold", truncate: true }),
        label({ text: () => (c() ? subtitle(c()!) : ""), size: 12, color: "$muted", truncate: true }),
      ),
      icon({ name: "refresh-cw", color: "$muted", hidden: () => !c()?.pending }),
      icon({ name: "circle-alert", class: "err", hidden: () => !c()?.syncError }),
    );
  };
  const emptiness = () => {
    if (!contactDocs.ready()) return "";
    if (all().length === 0) return "No contacts yet.";
    if (shown().length === 0) return "No contacts match.";
    return "";
  };
  const left = vstack(
    { grow: 1 },
    hstack(
      { gap: 8, padding: 10, align: "center" },
      label({ text: "Contacts", size: 20, weight: "bold", grow: 1 }),
      button({ icon: "user-plus", label: "New", class: "primary", onClick: startNew }),
    ),
    hstack({ padding: [0, 10, 6, 10] }, textField({ search: true, placeholder: "Search", control: searchField, value: search, onChange: setSearch, grow: 1 })),
    listStatus({ loading: contactDocs.loading, empty: emptiness }),
    virtualList(
      {
        count: () => shown().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => {
          const i = shown().findIndex((c) => c.id === openId());
          return i >= 0 ? [i] : [];
        },
        onSelectionChange: (rows) => {
          const c = shown()[rows[0]];
          if (c && c.id !== openId()) {
            setOpenId(c.id);
            cancel();
          }
        },
      },
      row,
    ),
    hstack({ padding: 10 }, label({ text: () => syncText(accountDocs()[0], all().filter((c) => !c.deleted).length, now()), size: 12, color: "$muted", truncate: true, grow: 1 })),
  );

  // --- The card ------------------------------------------------------------------

  const showOnMap = async (a: Address) => {
    try {
      await opens.openUrl(mapLink(a));
    } catch (err) {
      setProblem(`Couldn't open the map: ${(err as Error).message}`);
    }
  };
  /** The services the open contact syncs with. */
  const services = memo(() => (opened() ? syncServices(opened()!, accountDocs()[0]) : []));
  /** The open contact's entries of `kind`, each with its label. */
  const entries = (kind: Kind, name: string) => {
    const list = () => opened()?.[kind] ?? [];
    return vstack(
      { gap: 4, hidden: () => list().length === 0 },
      label({ text: name, size: 12, color: "$muted" }),
      each(
        () => list().map((e, i) => ({ ...e, i })),
        (e) => `${e.i}:${e.label ?? ""}:${e.value}`,
        (e) =>
          hstack(
            { gap: 12 },
            label({ text: () => e().label ?? "", color: "$muted", w: 80, truncate: true }),
            label({ text: () => e().value, grow: 1 }),
            ...(kind === "addresses"
              ? [button({ icon: "map-pin", label: "Map", onClick: () => void showOnMap(e() as Address) })]
              : []),
          ),
        { gap: 4 },
      ),
    );
  };
  const card = scroll(
    { grow: 1, hidden: () => editing() !== null || opened() === null },
    vstack(
      { gap: 16, padding: 24 },
      hstack(
        { gap: 16, align: "center" },
        avatar(() => (opened() ? initials(opened()!) : ""), 64),
        vstack(
          { gap: 4, grow: 1 },
          label({ text: () => opened()?.name ?? "", size: 24, weight: "bold" }),
          label({ text: () => (opened() ? workText(opened()!) : ""), color: "$muted" }),
        ),
        button({ icon: "pencil", label: "Edit", onClick: startEdit }),
        button({ icon: "trash-2", label: "Delete", onClick: () => setConfirming(true) }),
      ),
      // Where it syncs: a chip per service, or that it's only here.
      hstack(
        { gap: 8, wrap: true },
        each(
          services,
          (s) => `${s.name}:${s.account}`,
          (s) =>
            hstack(
              { gap: 6, align: "center", padding: [4, 10], class: "chip" },
              icon({ name: () => (s().state === "error" ? "cloud-alert" : s().state === "pending" ? "refresh-cw" : s().icon), size: 14, color: () => chipColor(s().state) }),
              label({ text: () => serviceText(s()), size: 12, color: () => chipColor(s().state) }),
            ),
          { gap: 8, hidden: () => services().length === 0 },
        ),
        hstack(
          { gap: 6, align: "center", padding: [4, 10], class: "chip", hidden: () => !opened() || services().length > 0 },
          icon({ name: "hard-drive", size: 14, color: "$muted" }),
          label({ text: "On this device only", size: 12, color: "$muted" }),
        ),
      ),
      label({ text: () => `Google refused the last change: ${opened()?.syncError ?? ""}`, class: "err", hidden: () => !opened()?.syncError }),
      label({ text: problem, class: "err", hidden: () => problem() === "" || editing() !== null }),
      ...KINDS.map((k) => entries(k.key, k.name)),
      vstack(
        { gap: 4, hidden: () => !birthdayText(opened()?.birthday ?? "") },
        label({ text: "Birthday", size: 12, color: "$muted" }),
        label({ text: () => birthdayText(opened()?.birthday ?? "") }),
      ),
      vstack(
        { gap: 4, hidden: () => !opened()?.notes },
        label({ text: "Notes", size: 12, color: "$muted" }),
        label({ text: () => opened()?.notes ?? "" }),
      ),
    ),
  );

  // --- The form ------------------------------------------------------------------

  const draft = () => editing()?.draft;
  const text = (key: "given" | "family" | "organization" | "title" | "birthday", placeholder: string) =>
    textField({
      placeholder,
      value: () => draft()?.[key] ?? "",
      onChange: (v) => change((d) => ({ ...d, [key]: v })),
      onSubmit: () => void save(),
      grow: 1,
    });
  /** Address `i()` of the draft: a field for each part; or, for one kept as
   * text alone (as some come from Google), that text and a way to fields. */
  const addressFields = (i: () => number) => {
    const a = () => draft()?.addresses[i()];
    const asText = () => {
      const x = a();
      return x !== undefined && x.value !== "" && !hasParts(x);
    };
    const part = (f: (typeof ADDRESS_FIELDS)[number]) =>
      textField({
        placeholder: f.name,
        value: () => a()?.[f.key] ?? "",
        onChange: (v) => change((d) => setAddressPart(d, i(), f.key, v)),
        onSubmit: () => void save(),
        // Narrow to start with, so two to a row share the row's width.
        w: 80,
        grow: 1,
      });
    const [street, extended, city, region, postalCode, country] = ADDRESS_FIELDS.map(part);
    return vstack(
      { gap: 6, grow: 1 },
      vstack(
        { gap: 6, hidden: () => !asText() },
        textArea({
          value: () => a()?.value ?? "",
          onChange: (v) => change((d) => setEntry(d, "addresses", i(), { value: v })),
          h: 64,
        }),
        hstack({}, button({ icon: "list", label: "Edit as fields", onClick: () => change((d) => splitAddress(d, i())) })),
      ),
      vstack(
        { gap: 6, hidden: asText },
        hstack({}, street!),
        hstack({}, extended!),
        hstack({ gap: 6 }, city!, region!),
        hstack({ gap: 6 }, postalCode!, country!),
      ),
    );
  };
  const kindFields = (k: (typeof KINDS)[number]) =>
    vstack(
      { gap: 6 },
      label({ text: k.name, size: 12, color: "$muted" }),
      each(
        () => (draft()?.[k.key] ?? []).map((_, i) => i),
        (i) => String(i),
        (i) =>
          hstack(
            // An address's fields are several rows: its label and Remove stay at the top.
            { gap: 8, align: k.key === "addresses" ? "start" : "center" },
            textField({
              placeholder: "label",
              value: () => draft()?.[k.key][i()]?.label ?? "",
              onChange: (v) => change((d) => setEntry(d, k.key, i(), { label: v })),
              w: 110,
            }),
            k.key === "addresses"
              ? addressFields(i)
              : textField({
                  placeholder: k.name,
                  value: () => draft()?.[k.key][i()]?.value ?? "",
                  onChange: (v) => change((d) => setEntry(d, k.key, i(), { value: v })),
                  onSubmit: () => void save(),
                  grow: 1,
                }),
            button({ icon: "x", label: "Remove", onClick: () => change((d) => removeEntry(d, k.key, i())) }),
          ),
        { gap: 6 },
      ),
      hstack({}, button({ icon: "plus", label: k.add, onClick: () => change((d) => addEntry(d, k.key, k.label)) })),
    );
  const form = scroll(
    { grow: 1, hidden: () => editing() === null },
    vstack(
      { gap: 14, padding: 24 },
      // Save and Cancel up top, where they stay in reach however long the form.
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => (editing()?.id ? "Edit contact" : "New contact"), size: 20, weight: "bold", grow: 1 }),
        button({ label: "Cancel", onClick: cancel }),
        button({ label: "Save", class: "primary", onClick: () => void save() }),
      ),
      label({ text: problem, class: "err", hidden: () => problem() === "" }),
      vstack(
        { gap: 6 },
        label({ text: "Name", size: 12, color: "$muted" }),
        hstack({ gap: 8 }, text("given", "Given name"), text("family", "Family name")),
      ),
      vstack(
        { gap: 6 },
        label({ text: "Work", size: 12, color: "$muted" }),
        hstack({ gap: 8 }, text("organization", "Organization"), text("title", "Job title")),
      ),
      ...KINDS.map(kindFields),
      vstack(
        { gap: 6 },
        label({ text: "Birthday", size: 12, color: "$muted" }),
        hstack(
          { gap: 8, align: "center" },
          text("birthday", "1990-04-12, or 04-12"),
          button({
            icon: "calendar",
            label: "Choose",
            onClick: () =>
              // The picker keeps a day without a year as --04-12; the form shows 04-12.
              birthdayPicker.open(parseBirthday(draft()?.birthday ?? "") ?? "", (v) => change((d) => ({ ...d, birthday: v.replace(/^--/, "") }))),
          }),
        ),
      ),
      vstack(
        { gap: 6 },
        label({ text: "Notes", size: 12, color: "$muted" }),
        textArea({ value: () => draft()?.notes ?? "", onChange: (v) => change((d) => ({ ...d, notes: v })), h: 110 }),
      ),
    ),
  );

  const nothing = vstack(
    { grow: 1, align: "center", justify: "center", hidden: () => editing() !== null || opened() !== null },
    label({ text: () => (all().length === 0 ? "" : "Choose a contact."), color: "$muted" }),
  );

  const confirm = dialog(
    { hidden: () => !confirming(), onCancel: () => setConfirming(false), gap: 14, padding: 20, w: 400 },
    label({ text: () => `Delete ${opened()?.name ?? "this contact"}?`, size: 18, weight: "bold" }),
    label({ text: () => (opened()?.atGoogle ? "It's deleted from your Google contacts too." : "It hasn't reached Google yet.") }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: () => setConfirming(false) }),
      button({ label: "Delete", class: "danger", onClick: () => void remove() }),
    ),
  );

  return vstack(
    { grow: 1 },
    split({ ratio: 0.36, grow: 1 }, left, vstack({ grow: 1 }, card, form, nothing)),
    confirm,
    birthdayPicker.node,
  );
});
