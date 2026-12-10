// The date picker: a dialog with a month's calendar, for choosing a day. The
// month and year can be stepped with the arrows, chosen from the menu or typed,
// so a day decades back (a birthday) is a few clicks away. With `allowNoYear`,
// "No year" chooses a day of any year (`--04-12`), as a birthday whose year
// isn't known is kept. One per window is enough: make it, put its `node` last
// in the view (a dialog is drawn over what comes before it), and `open` it
// with the date and what to do with the one chosen.
//
//   const picker = datePicker({ allowNoYear: true, title: "Birthday" });
//   button({ icon: "calendar", label: "Choose", onClick: () => picker.open(value(), setValue) });
//   ...
//   vstack({}, ..., picker.node);
//
// Dates are ISO 8601 text (date.ts): `1990-04-12`, `--04-12`, or "" for none.
// Clicking a day chooses it and closes; Clear (with `clearable`) chooses "";
// Cancel and Escape leave it as it was.

import { formatIsoDate, monthNames, weekdayNames, monthGrid, parseIsoDate, stepMonth } from "./date.ts";
import { signal, untrack } from "./signals.ts";
import { button, checkbox, dialog, hstack, label, select, textField, vstack, type UiNode } from "./ui.ts";

export interface DatePickerOptions {
  /** The dialog's title (default "Choose a date"). */
  title?: string;
  /** Offer "No year", for a day of any year (a birthday). */
  allowNoYear?: boolean;
  /** Offer Clear, which chooses no date (""). */
  clearable?: boolean;
  /** What today is, for the Today button and its mark (default: the clock). */
  today?: () => Date;
}

export interface DatePicker {
  /** The dialog: put it last in the view. */
  node: UiNode;
  /** Show it at `date` (or this month, for "" or a date it can't read), calling
   * `onPick` with the date chosen. */
  open(date: string, onPick: (date: string) => void): void;
  /** Close it, choosing nothing. */
  close(): void;
}

/** A day's square. */
const CELL = 40;

export function datePicker(options: DatePickerOptions = {}): DatePicker {
  const today = options.today ?? (() => new Date());
  const [open, setOpen] = signal(false);
  // The month shown; `year` stays while "No year" is on, so turning it off
  // brings it back.
  const [month, setMonth] = signal(1);
  const [year, setYear] = signal(2000);
  const [yearText, setYearText] = signal("2000");
  const [noYear, setNoYear] = signal(false);
  const [chosen, setChosen] = signal("");
  let onPick: (date: string) => void = () => {};

  const shownYear = () => (noYear() ? undefined : year());
  const days = () => monthGrid(month(), shownYear());
  const show = (m: number, y: number) => {
    setMonth(m);
    setYear(y);
    setYearText(String(y));
  };
  const step = (by: number) => {
    const [m, y] = stepMonth(untrack(month), untrack(year), by);
    show(m, y ?? untrack(year));
  };
  const pick = (date: string) => {
    setOpen(false);
    onPick(date);
  };
  const dateAt = (i: number) => {
    const day = days()[i] ?? 0;
    return day === 0 ? "" : formatIsoDate({ year: shownYear(), month: month(), day });
  };
  const isToday = (i: number) => {
    const t = today();
    return !noYear() && dateAt(i) === formatIsoDate({ year: t.getFullYear(), month: t.getMonth() + 1, day: t.getDate() });
  };

  const cell = (i: number) =>
    vstack(
      { w: CELL, h: CELL - 6, align: "stretch", justify: "center" },
      button({
        label: () => String(days()[i] || ""),
        hidden: () => days()[i] === 0,
        class: () => (dateAt(i) === chosen() ? "primary" : isToday(i) ? "calendar-day calendar-today" : "calendar-day"),
        onClick: () => pick(untrack(() => dateAt(i))),
        h: CELL - 6,
      }),
    );
  const week = (w: number) =>
    hstack(
      { gap: 0, hidden: () => days().slice(w * 7, w * 7 + 7).every((d) => d === 0) },
      ...Array.from({ length: 7 }, (_, d) => cell(w * 7 + d)),
    );

  // In the app's language (Settings' Language, as LANG).
  const months = monthNames();
  const node = dialog(
    { hidden: () => !open(), onCancel: () => setOpen(false), gap: 10, padding: 16, w: CELL * 7 + 32 },
    label({ text: options.title ?? "Choose a date", size: 16, weight: "bold" }),
    hstack(
      { gap: 6, align: "center" },
      button({ icon: "chevron-left", label: "", onClick: () => step(-1), w: 32 }),
      select({
        options: months,
        value: () => months[month() - 1] ?? "",
        onChange: (name) => {
          const i = months.indexOf(name);
          if (i >= 0) setMonth(i + 1);
        },
        grow: 1,
      }),
      textField({
        w: 68,
        value: yearText,
        placeholder: "Year",
        hidden: noYear,
        onChange: (s) => {
          setYearText(s);
          if (/^\d{4}$/.test(s.trim())) setYear(Number(s.trim()));
        },
      }),
      button({ icon: "chevron-right", label: "", onClick: () => step(1), w: 32 }),
    ),
    checkbox({ label: "No year", checked: noYear, onChange: setNoYear, hidden: !options.allowNoYear }),
    // Weekdays mean nothing for a day of any year.
    hstack(
      { gap: 0, hidden: noYear },
      ...weekdayNames().map((d) => label({ text: d, w: CELL, size: 12, color: "$muted", align: "center" })),
    ),
    vstack({ gap: 2 }, ...Array.from({ length: 6 }, (_, w) => week(w))),
    hstack(
      { gap: 8, align: "center" },
      button({
        label: "Today",
        onClick: () => {
          const t = today();
          setNoYear(false);
          show(t.getMonth() + 1, t.getFullYear());
        },
      }),
      vstack({ grow: 1 }),
      button({ label: "Clear", hidden: !options.clearable, onClick: () => pick("") }),
      button({ label: "Cancel", onClick: () => setOpen(false) }),
    ),
  );

  return {
    node,
    open(date, f) {
      onPick = f;
      const d = parseIsoDate(date);
      const t = today();
      const withoutYear = d !== null && d.year === undefined && options.allowNoYear === true;
      setChosen(d ? formatIsoDate(d) : "");
      setNoYear(withoutYear);
      show(d?.month ?? t.getMonth() + 1, d?.year ?? t.getFullYear());
      setOpen(true);
    },
    close: () => setOpen(false),
  };
}
