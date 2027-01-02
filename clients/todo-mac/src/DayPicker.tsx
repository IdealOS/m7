import { parseDate } from "@internationalized/date";
import { CalendarDays, Check, ChevronLeft, ChevronRight } from "lucide-react";
import {
  Button,
  Calendar,
  CalendarCell,
  CalendarGrid,
  Dialog,
  DialogTrigger,
  Heading,
  ListBox,
  ListBoxItem,
  Popover,
} from "react-aria-components";
import { dayText, parseDay } from "../../../apps/todo/src/todo.ts";
import type { Day } from "../../../apps/todo/src/todo.ts";

interface Props {
  /** What's picked now, null for neither a day nor Someday. */
  day: Day | "someday" | null;
  today: Day;
  onPick(day: Day | "someday" | null): void;
}

/** The days to pick by name, as the rules for typed ones have them. */
const NAMED = ["Today", "Tomorrow", "Next week"];

/** Scroll the menu to the calendar's picked day, once it has its place: on a phone it may not all fit. */
const showPicked = (calendar: HTMLDivElement | null) => {
  const frame = requestAnimationFrame(() =>
    calendar?.querySelector("[data-selected]")?.scrollIntoView?.({ block: "nearest" }),
  );
  return () => cancelAnimationFrame(frame);
};

/** A button for a menu of days, with a calendar for the rest. */
export function DayPicker({ day, today, onPick }: Props) {
  const named = NAMED.flatMap((name) => {
    const d = parseDay(name, today);
    return d ? [{ id: d, name, about: name === "Next week" ? dayText(d, today) : "" }] : [];
  });
  const listed = day === "someday" ? [day] : named.filter((n) => n.id === day).map((n) => n.id);
  const date = day === "someday" ? null : day;
  return (
    <DialogTrigger>
      <Button className="day-button" aria-label="Pick a day">
        <CalendarDays size={16} aria-hidden />
      </Button>
      <Popover className="day-popover" placement="bottom end">
        <Dialog aria-label="Pick a day">
          {({ close }) => {
            const pick = (d: Day | "someday" | null) => {
              onPick(d);
              close();
            };
            return (
              <>
                <ListBox
                  className="day-list"
                  aria-label="Days"
                  // On what's picked, which is in the calendar if it isn't here.
                  autoFocus={listed.length || day === null ? "first" : false}
                  selectionMode="single"
                  selectedKeys={listed}
                  onSelectionChange={(keys) => {
                    // None when it's the one picked already.
                    const [id] = keys;
                    if (id === undefined) close();
                    else pick(id === "none" ? null : String(id));
                  }}
                >
                  {named.map((n) => (
                    <ListBoxItem key={n.id} id={n.id} textValue={n.name}>
                      {n.name} <span className="day-about">{n.about}</span>
                      {n.id === day && <Check size={16} aria-hidden />}
                    </ListBoxItem>
                  ))}
                  <ListBoxItem id="someday" textValue="Someday">
                    Someday {day === "someday" && <Check size={16} aria-hidden />}
                  </ListBoxItem>
                  {day !== null && <ListBoxItem id="none">No day</ListBoxItem>}
                </ListBox>
                <Calendar
                  className="calendar"
                  aria-label="Calendar"
                  ref={listed.length ? undefined : showPicked}
                  autoFocus={day !== null && !listed.length}
                  value={date === null ? null : parseDate(date)}
                  defaultFocusedValue={parseDate(date ?? today)}
                  onChange={(d) => pick(d.toString())}
                >
                  <header>
                    <Button className="icon-button" slot="previous">
                      <ChevronLeft size={16} aria-hidden />
                    </Button>
                    <Heading />
                    <Button className="icon-button" slot="next">
                      <ChevronRight size={16} aria-hidden />
                    </Button>
                  </header>
                  <CalendarGrid weekdayStyle="short">
                    {(d) => <CalendarCell date={d} className={d.toString() === today ? "day today" : "day"} />}
                  </CalendarGrid>
                </Calendar>
              </>
            );
          }}
        </Dialog>
      </Popover>
    </DialogTrigger>
  );
}
