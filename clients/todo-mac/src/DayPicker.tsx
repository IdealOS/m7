import { parseDate } from "@internationalized/date";
import { CalendarDays, ChevronLeft, ChevronRight } from "lucide-react";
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
  day: Day | null;
  today: Day;
  /** Whether there's a day, or Someday, to take off. */
  isSet: boolean;
  onPick(day: Day | "someday" | null): void;
}

/** The days to pick by name, as the rules for typed ones have them. */
const NAMED = ["Today", "Tomorrow", "Next week"];

/** A button for a menu of days, with a calendar for the rest. */
export function DayPicker({ day, today, isSet, onPick }: Props) {
  const named = NAMED.flatMap((name) => {
    const d = parseDay(name, today);
    return d ? [{ id: d, name, about: name === "Next week" ? dayText(d, today) : "" }] : [];
  });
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
                  autoFocus="first"
                  onAction={(id) => pick(id === "none" ? null : id === "someday" ? id : String(id))}
                >
                  {named.map((n) => (
                    <ListBoxItem key={n.id} id={n.id} textValue={n.name}>
                      {n.name} <span className="day-about">{n.about}</span>
                    </ListBoxItem>
                  ))}
                  <ListBoxItem id="someday">Someday</ListBoxItem>
                  {isSet && <ListBoxItem id="none">No day</ListBoxItem>}
                </ListBox>
                <Calendar
                  className="calendar"
                  aria-label="Calendar"
                  value={day === null ? null : parseDate(day)}
                  defaultFocusedValue={parseDate(day ?? today)}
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
