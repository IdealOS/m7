import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "moxonkit";
import {
  addDays,
  daysBetween,
  areaOf,
  checklistText,
  checklistTyped,
  checklistWith,
  counts,
  dayText,
  deadlineText,
  longDay,
  link,
  movedTo,
  blankTodo,
  newTodo,
  orderAfter,
  orderBefore,
  parseDay,
  pastedTodos,
  progress,
  progressText,
  projectOf,
  quickEntry,
  reorder,
  rowMove,
  rowsFor,
  scheduled,
  search,
  tagsFrom,
  todoOf,
  todosIn,
  todosText,
  tree,
  unfiled,
  treeMove,
  type Todo,
  type View,
} from "../src/todo.ts";
import { calendarsOf, eventsByDay, eventsOf, eventTimeText } from "../src/events.ts";

/** Monday 30 November 2026, as in app-shot. */
const TODAY = "2026-11-30";
let n = 0;
const doc = (type: string, data: Record<string, unknown>, id = `d${++n}`): Doc => ({ id, type, created: n, updated: n, data });
const todo = (data: Record<string, unknown>, id?: string): Todo => todoOf(doc("Todo", { title: "t", ...data }, id));
const titles = (ts: Todo[]) => ts.map((t) => t.title);
const view = (kind: View["kind"], id = ""): View => (kind === "project" || kind === "area" ? { kind, id } : ({ kind } as View));

test("documents are read defensively: links, days, starts and checklists", () => {
  const t = todoOf(
    doc("Todo", {
      title: "Paint",
      start: "nonsense",
      when: "30 Nov",
      deadline: "2026-12-04",
      project: { $link: "p1" },
      area: "a1",
      tags: ["home", 3, " ", "home"],
      checklist: [{ text: "Tape", done: true }, "junk", { id: "x", text: "Roll" }],
    }),
  );
  assert.equal(t.start, "inbox");
  assert.equal(t.when, null, "not a YYYY-MM-DD day");
  assert.equal(t.deadline, "2026-12-04");
  assert.equal(t.project, "p1");
  assert.equal(t.area, null, "an area is a link, not a string");
  assert.deepEqual(t.tags, ["home"]);
  assert.deepEqual(t.checklist, [
    { id: "item0", text: "Tape", done: true },
    { id: "x", text: "Roll", done: false },
  ]);
  assert.equal(t.completed, null);
  assert.equal(projectOf(doc("Project", { title: "P", area: link("a1") })).area, "a1");
  assert.equal(areaOf(doc("Area", { title: "Home", order: 2 })).order, 2);
});

test("days: arithmetic, words for them, and deadlines", () => {
  assert.equal(addDays(TODAY, 2), "2026-12-02");
  assert.equal(addDays("2026-12-31", 1), "2027-01-01");
  assert.equal(dayText(TODAY, TODAY, "en-GB"), "Today");
  assert.equal(dayText("2026-12-01", TODAY, "en-GB"), "Tomorrow");
  assert.equal(dayText("2026-11-29", TODAY, "en-GB"), "Yesterday");
  assert.equal(dayText("2026-12-01", TODAY, "de-DE"), "Morgen");
  assert.equal(dayText("2026-12-03", TODAY, "en-GB"), "Thu");
  assert.equal(dayText("2026-12-11", TODAY, "en-GB"), "Fri 11 Dec");
  assert.equal(dayText("2027-01-04", TODAY, "en-GB"), "4 Jan 2027");
  assert.equal(dayText("2026-12-11", TODAY, "en-US"), "Fri, Dec 11");
  assert.equal(dayText("2026-12-11", TODAY, "de-DE"), "Fr., 11. Dez.");
  assert.equal(deadlineText(TODAY, TODAY), "Due today");
  assert.equal(deadlineText("2026-12-04", TODAY), "4 days left");
  assert.equal(deadlineText("2026-11-28", TODAY, "en-US"), "2 days late");
  assert.equal(deadlineText("2026-11-29", TODAY, "en-US"), "1 day late");
  assert.equal(longDay(TODAY, "en-US"), "Monday, November 30");
  assert.equal(longDay(TODAY, "de-DE"), "Montag, 30. November");
});

test("typed days: words, weekdays, offsets, dates, and what isn't understood", () => {
  const p = (s: string, someday = false) => parseDay(s, TODAY, someday);
  assert.equal(p(""), null);
  assert.equal(p("today"), TODAY);
  assert.equal(p("Tomorrow"), "2026-12-01");
  assert.equal(p("fri"), "2026-12-04");
  assert.equal(p("monday"), "2026-12-07", "a weekday is the next one, not today");
  assert.equal(p("next week"), "2026-12-07");
  assert.equal(p("this weekend"), "2026-12-05");
  assert.equal(p("in 3 days"), "2026-12-03");
  assert.equal(p("+10"), "2026-12-10");
  assert.equal(p("2w"), "2026-12-14");
  assert.equal(p("4 dec"), "2026-12-04");
  assert.equal(p("Dec 4"), "2026-12-04");
  assert.equal(p("march 1"), "2027-03-01", "a date already past this year is next year's");
  assert.equal(p("1 mar 2028"), "2028-03-01");
  assert.equal(p("2026-12-25"), "2026-12-25");
  assert.equal(p("2026-02-30"), undefined);
  assert.equal(p("31 feb"), undefined);
  assert.equal(p("someday"), undefined, "not for a deadline");
  assert.equal(p("someday", true), "someday");
  assert.equal(p("soon"), undefined);
  assert.equal(p("12"), undefined, "a bare number is ambiguous");
});

test("each list holds the to-dos its rules say", () => {
  const all = [
    todo({ title: "inbox" }),
    todo({ title: "today", start: "anytime", when: TODAY }),
    todo({ title: "late", start: "anytime", when: "2026-11-20" }),
    todo({ title: "due", start: "anytime", deadline: TODAY }),
    todo({ title: "later", start: "anytime", when: "2026-12-04" }),
    todo({ title: "anytime", start: "anytime" }),
    todo({ title: "project", start: "anytime", project: link("p1") }),
    todo({ title: "unsorted project", project: link("p1") }),
    todo({ title: "someday", start: "someday" }),
    todo({ title: "done", start: "anytime", completed: 5 }),
    todo({ title: "done later", start: "anytime", completed: 9 }),
  ];
  const list = (v: View) => titles(todosIn(all, v, TODAY));
  assert.deepEqual(list(view("inbox")), ["inbox"]);
  assert.deepEqual(list(view("today")), ["today", "late", "due"]);
  assert.deepEqual(list(view("upcoming")), ["later"]);
  assert.deepEqual(list(view("anytime")), ["today", "late", "due", "anytime", "project", "unsorted project"]);
  assert.deepEqual(list(view("someday")), ["someday"]);
  assert.deepEqual(list(view("logbook")), ["done later", "done"]);
  assert.deepEqual(list(view("project", "p1")), ["project", "unsorted project"]);
  assert.deepEqual(counts(all, TODAY), { inbox: 1, today: 3, late: 0 });
});

test("a to-do completed today stays in its lists until the day ends, then is logged", () => {
  const start = new Date(2026, 10, 30).getTime();
  const all = [
    todo({ title: "just before midnight", start: "anytime", when: TODAY, completed: start - 1 }),
    todo({ title: "at midnight", start: "anytime", when: TODAY, completed: start }),
    todo({ title: "tonight", start: "anytime", when: TODAY, project: link("p"), completed: start + 23 * 3_600_000 }),
  ];
  const list = (kind: View["kind"], day = TODAY) => titles(todosIn(all, view(kind, "p"), day));
  assert.deepEqual(list("today"), ["at midnight", "tonight"]);
  assert.deepEqual(list("project"), ["tonight"]);
  assert.deepEqual(list("logbook"), ["just before midnight"]);
  assert.equal(counts(all, TODAY).today, 0, "completed ones aren't counted");
  assert.deepEqual(list("today", "2026-12-01"), []);
  assert.deepEqual(list("logbook", "2026-12-01"), ["tonight", "at midnight", "just before midnight"]);
});

test("to-dos are in their order, and Upcoming is by day with headings", () => {
  const all = [
    todo({ title: "b", start: "anytime", when: "2026-12-04", order: 1 }),
    todo({ title: "a", start: "anytime", when: "2026-12-02", order: 5 }),
    todo({ title: "c", start: "anytime", when: "2026-12-04", order: 0 }),
  ];
  const rows = rowsFor(view("upcoming"), all, [], TODAY);
  assert.deepEqual(
    rows.map((r) => (r.kind === "heading" ? `[${r.text}]` : r.kind === "todo" ? r.todo.title : "?")),
    ["[Wed]", "a", "[Fri]", "c", "b"],
  );
});

test("an area lists its projects then its own to-dos; the Logbook its completed projects too", () => {
  const projects = [
    projectOf(doc("Project", { title: "Kitchen", area: link("a1"), order: 2 })),
    projectOf(doc("Project", { title: "Garden", area: link("a1"), order: 1 })),
    projectOf(doc("Project", { title: "Shed", area: link("a1"), completed: 7 })),
  ];
  const todos = [
    todo({ title: "Call", start: "anytime", area: link("a1") }),
    todo({ title: "In kitchen", start: "anytime", area: link("a1"), project: link(projects[0].id) }),
    todo({ title: "Old", completed: 3 }),
  ];
  const label = (r: ReturnType<typeof rowsFor>[number]) => (r.kind === "todo" ? r.todo.title : r.kind === "project" ? r.project.title : r.kind === "event" ? r.event.title : r.text);
  assert.deepEqual(rowsFor(view("area", "a1"), todos, projects, TODAY).map(label), ["Garden", "Kitchen", "Call"]);
  assert.deepEqual(rowsFor(view("logbook"), todos, projects, TODAY).map(label), ["Shed", "Old"]);
});

test("a project's progress counts its completed to-dos", () => {
  const all = [todo({ project: link("p") }), todo({ project: link("p"), completed: 1 }), todo({ project: link("q") })];
  assert.deepEqual(progress("p", all), { done: 1, total: 2 });
  assert.equal(progressText(progress("p", all)), "1 of 2");
  assert.equal(progressText(progress("none", all)), "");
});

test("search finds words in titles, notes, checklists, tags and project titles", () => {
  const all = [
    todo({ title: "Buy paint", tags: ["errands"], start: "anytime" }),
    todo({ title: "Call Zoë", notes: "about the café", start: "anytime" }),
    todo({ title: "Prep", checklist: [{ text: "Sand the walls" }], project: link("p1"), completed: 4 }),
  ];
  const project = (id: string | null) => (id === "p1" ? "Kitchen repaint" : "");
  assert.deepEqual(titles(search(all, "#errands", project)), ["Buy paint"]);
  assert.deepEqual(titles(search(all, "zoe cafe", project)), ["Call Zoë"], "accents don't matter");
  assert.deepEqual(titles(search(all, "walls", project)), ["Prep"]);
  assert.deepEqual(titles(search(all, "kitchen", project)), ["Prep"]);
  assert.deepEqual(search(all, "  ", project), []);
});

test("quick entry takes #tags out of the title, and files the to-do where it was typed", () => {
  assert.deepEqual(quickEntry("Buy milk #errands #Home #HOME"), { title: "Buy milk", tags: ["errands", "home"] });
  assert.deepEqual(tagsFrom("home, #work  home,, errands"), ["home", "work", "errands"]);
  assert.equal(newTodo("  #only-tags ", view("inbox"), TODAY, 1), null);
  assert.deepEqual(newTodo("Milk", view("inbox"), TODAY, 3), { title: "Milk", notes: "", checklist: [], tags: [], start: "inbox", order: 3 });
  assert.equal(newTodo("Milk", view("today"), TODAY, 1)?.when, TODAY);
  assert.equal(newTodo("Milk", view("upcoming"), TODAY, 1)?.when, "2026-12-01");
  assert.equal(newTodo("Milk", view("someday"), TODAY, 1)?.start, "someday");
  assert.deepEqual(newTodo("Milk", view("project", "p1"), TODAY, 1)?.project, { $link: "p1" });
  assert.deepEqual(newTodo("Milk", view("area", "a1"), TODAY, 1)?.area, { $link: "a1" });
});

test("a new task goes in the list shown, without a title yet", () => {
  assert.deepEqual(blankTodo(view("today"), TODAY, 2), { title: "", notes: "", checklist: [], tags: [], start: "anytime", order: 2, when: TODAY });
  assert.equal(blankTodo(view("inbox"), TODAY, 1).start, "inbox");
});

test("a new to-do goes on top, several as a block, and a project at the end", () => {
  const items = [{ order: 4 }, { order: -2 }, { order: 7 }];
  assert.equal(orderBefore(items), -3);
  // Three go at -5, -4 and -3.
  assert.equal(orderBefore(items, 3), -5);
  assert.ok(orderBefore([]) < orderAfter([]));
  assert.equal(orderAfter(items), 8);
});

test("copied to-dos are lines of title and tags, and pasting them makes them again", () => {
  const text = todosText([todo({ title: "Buy milk", tags: ["errands", "Home"] }), todo({ title: "Call Sam" })]);
  assert.equal(text, "Buy milk #errands #home\nCall Sam");
  assert.deepEqual(pastedTodos(text), ["Buy milk #errands #home", "Call Sam"]);
  assert.deepEqual(pastedTodos("a\r\n\n  \n#only\nb"), ["a", "b"], "blank lines and tag-only lines make nothing");
  assert.deepEqual(quickEntry(pastedTodos(text)[0]), { title: "Buy milk", tags: ["errands", "home"] });
});

test("scheduling and moving change the fields that place a to-do", () => {
  const inbox = todo({});
  assert.deepEqual(scheduled(inbox, "2026-12-04"), { when: "2026-12-04", start: "anytime" });
  assert.deepEqual(scheduled(inbox, "someday"), { when: null, start: "someday" });
  assert.deepEqual(scheduled(inbox, null), { when: null, start: "inbox" });
  assert.deepEqual(scheduled(todo({ start: "someday", project: link("p") }), null), { when: null, start: "anytime" });

  assert.deepEqual(movedTo(inbox, view("project", "p1"), TODAY, 0), { project: { $link: "p1" }, area: null, start: "anytime" });
  assert.deepEqual(movedTo(inbox, view("area", "a1"), TODAY, 0), { area: { $link: "a1" }, project: null, start: "anytime" });
  assert.equal(movedTo(inbox, view("inbox"), TODAY, 0), null, "already there");
  const filed = todo({ start: "anytime", project: link("p1"), when: TODAY });
  assert.deepEqual(movedTo(filed, view("inbox"), TODAY, 0), { start: "inbox", when: null, project: null, area: null });
  assert.equal(movedTo(filed, view("today"), TODAY, 0), null);
  assert.deepEqual(movedTo(filed, view("someday"), TODAY, 0), { start: "someday", when: null });
  assert.deepEqual(movedTo(filed, view("logbook"), TODAY, 42), { completed: 42 });
  assert.deepEqual(unfiled(filed), { project: null, area: null });
  assert.equal(unfiled(inbox), null);
  const later = todo({ start: "anytime", when: "2026-12-10" });
  assert.deepEqual(movedTo(later, view("anytime"), TODAY, 0), { start: "anytime", when: null });
  // Each move puts it in the list it was moved to.
  for (const kind of ["inbox", "today", "anytime", "someday", "upcoming"] as const) {
    const patch = movedTo(later, view(kind), TODAY, 0) ?? {};
    const moved = todoOf(doc("Todo", { title: "t", start: "anytime", when: "2026-12-10", ...patch }));
    assert.ok(todosIn([moved], view(kind), TODAY).length === 1, `moved to ${kind}`);
  }
});

test("checklists change by item", () => {
  const list = [
    { id: "a", text: "Tape", done: false },
    { id: "b", text: "Sand", done: false },
  ];
  assert.deepEqual(checklistWith(list, "b", { done: true })[1], { id: "b", text: "Sand", done: true });
  assert.deepEqual(checklistWith(list, "a", null).map((c) => c.id), ["b"]);
  assert.equal(checklistText(checklistWith(list, "b", { done: true })), "1/2");
  assert.equal(checklistText([]), "");
});

test("what's typed in a checklist is kept when another to-do is opened", () => {
  const list = [
    { id: "a", text: "Tape", done: true },
    { id: "b", text: "Sand", done: false },
  ];
  assert.equal(checklistTyped(list, new Map(), " ", "c"), null, "nothing typed");
  assert.equal(checklistTyped(list, new Map([["b", "Sand"], ["gone", "x"]]), "", "c"), null, "the same text, and an item since removed");
  assert.deepEqual(checklistTyped(list, new Map([["a", "Tape edges"], ["b", "Sand walls"]]), "", "c"), [
    { id: "a", text: "Tape edges", done: true },
    { id: "b", text: "Sand walls", done: false },
  ]);
  assert.deepEqual(checklistTyped(list, new Map(), " Prime ", "c"), [...list, { id: "c", text: "Prime", done: false }]);
});

test("reordering moves one item between its neighbours, or numbers them all again", () => {
  const items = [
    { id: "a", order: 1 },
    { id: "b", order: 2 },
    { id: "c", order: 3 },
  ];
  assert.deepEqual(reorder(items, 0, 2), [["a", 4]], "to the end");
  assert.deepEqual(reorder(items, 2, 0), [["c", 0]], "to the start");
  assert.deepEqual(reorder(items, 0, 1), [["a", 2.5]], "between b and c");
  assert.deepEqual(reorder(items, 2, 1), [["c", 1.5]]);
  assert.deepEqual(reorder(items, 1, 1), []);
  assert.deepEqual(reorder(items, 5, 0), []);
  const tight = [
    { id: "a", order: 1 },
    { id: "b", order: 1 },
    { id: "c", order: 1 },
  ];
  // a keeps its 1, so only c and b change.
  assert.deepEqual(reorder(tight, 2, 1), [
    ["c", 2],
    ["b", 3],
  ]);
});

test("the sidebar tree: loose projects, then areas with theirs; dragging moves within and between areas", () => {
  const home = areaOf(doc("Area", { title: "Home", order: 1 }, "home"));
  const work = areaOf(doc("Area", { title: "Work", order: 2 }, "work"));
  const ps = [
    projectOf(doc("Project", { title: "Kitchen", area: link("home"), order: 1 }, "kitchen")),
    projectOf(doc("Project", { title: "Garden", area: link("home"), order: 2 }, "garden")),
    projectOf(doc("Project", { title: "Q1", area: link("work"), order: 1 }, "q1")),
    projectOf(doc("Project", { title: "Portuguese", order: 1 }, "pt")),
    projectOf(doc("Project", { title: "Done", order: 1, completed: 1 }, "done")),
  ];
  const rows = tree([work, home], ps);
  const names = rows.map((r) => (r.kind === "area" ? r.area.title.toUpperCase() : r.project.title));
  assert.deepEqual(names, ["Portuguese", "HOME", "Kitchen", "Garden", "WORK", "Q1"]);

  // Garden (3) above Kitchen (2).
  assert.deepEqual(treeMove(rows, 3, 2), [["garden", { order: 0 }]]);
  // Kitchen (2) dropped after Q1 (the end): into Work, after Q1.
  assert.deepEqual(treeMove(rows, 2, 5), [["kitchen", { order: 2, area: { $link: "work" } }]]);
  // Q1 (5) dropped at the very top: no area.
  assert.deepEqual(treeMove(rows, 5, 0), [["q1", { order: 0, area: null }]]);
  // Work (4) dropped above Home (1): first of the areas.
  assert.deepEqual(treeMove(rows, 4, 1), [["work", { order: 0 }]]);
  // Home (1) dropped at the end: after Work.
  assert.deepEqual(treeMove(rows, 1, 5), [["home", { order: 3 }]]);
});

test("dragging in a list moves to-dos among to-dos and projects among projects", () => {
  const projects = [projectOf(doc("Project", { title: "P1", area: link("a"), order: 1 }, "p1")), projectOf(doc("Project", { title: "P2", area: link("a"), order: 2 }, "p2"))];
  const todos = [todo({ title: "T1", start: "anytime", area: link("a"), order: 1 }, "t1"), todo({ title: "T2", start: "anytime", area: link("a"), order: 2 }, "t2")];
  const rows = rowsFor(view("area", "a"), todos, projects, TODAY);
  // P1 P2 T1 T2
  assert.deepEqual(rowMove(rows, 3, 0), [["t2", { order: 0 }]], "a to-do dropped among the projects goes first of the to-dos");
  assert.deepEqual(rowMove(rows, 0, 3), [["p1", { order: 3 }]], "a project dropped among the to-dos goes last of the projects");
  assert.deepEqual(rowMove(rows, 2, 3), [["t1", { order: 3 }]]);
  const upcoming = rowsFor(view("upcoming"), [todo({ start: "anytime", when: "2026-12-02" })], [], TODAY);
  assert.deepEqual(rowMove(upcoming, 0, 1), [], "a heading doesn't move");
});

test("day arithmetic across months, years, leap days and clock changes", () => {
  assert.equal(addDays("2028-02-28", 1), "2028-02-29");
  assert.equal(addDays("2026-12-31", 1), "2027-01-01");
  assert.equal(addDays("2026-03-01", -1), "2026-02-28");
  assert.equal(daysBetween("2026-03-07", "2026-03-09"), 2, "across the US spring-forward");
  assert.equal(daysBetween("2026-12-31", "2026-01-01"), -364);
  assert.equal(parseDay("2026-02-29", TODAY), undefined);
  assert.equal(parseDay("29 feb", TODAY), "2028-02-29", "the next 29 February");
});

// --- Calendar events in Upcoming (#602) ---------------------------------------------

const LA = "America/Los_Angeles";
const ev = (data: Record<string, unknown>) => doc("Event", { calendar: "work", ...data });

test("events are read from their documents: hidden calendars, cancelled and deleted ones left out", () => {
  const cals = calendarsOf([
    doc("Calendar", { calendarId: "work", color: "#ff0000" }),
    doc("Calendar", { calendarId: "hidden", color: "#00ff00", hidden: true }),
  ]);
  const events = eventsOf(
    [
      ev({ title: "Standup", startMs: 1, endMs: 2 }),
      ev({ title: "Secret", calendar: "hidden", startMs: 1, endMs: 2 }),
      ev({ title: "Off", status: "cancelled", startMs: 1, endMs: 2 }),
      ev({ title: "Gone", deleted: true, startMs: 1, endMs: 2 }),
      ev({ calendar: "other", startMs: 5, endMs: 1 }),
    ],
    cals,
  );
  assert.deepEqual(events.map((e) => [e.title, e.color, e.endMs]), [
    ["Standup", "#ff0000", 2],
    ["(No title)", "#4f8fe8", 5],
  ]);
});

test("events go on each day they're on, in the time zone, all-day ones first", () => {
  const events = eventsOf(
    [
      // 9:30–10 on Dec 2 in Los Angeles.
      ev({ title: "Dentist", start: "2026-12-02T09:30:00-08:00", startMs: Date.parse("2026-12-02T17:30:00Z"), endMs: Date.parse("2026-12-02T18:00:00Z") }),
      // Dec 2 and 3, all day (Google's end is the day after).
      ev({ title: "Trip", allDay: true, start: "2026-12-02", end: "2026-12-04", startMs: Date.parse("2026-12-02"), endMs: Date.parse("2026-12-04") }),
      // 11 pm Dec 3 to 1 am Dec 4.
      ev({ title: "Late", startMs: Date.parse("2026-12-04T07:00:00Z"), endMs: Date.parse("2026-12-04T09:00:00Z") }),
      // Before the range.
      ev({ title: "Past", startMs: Date.parse("2026-11-20T17:00:00Z"), endMs: Date.parse("2026-11-20T18:00:00Z") }),
    ],
    new Map(),
  );
  const days = eventsByDay(events, "2026-12-01", "2026-12-31", LA);
  const titles = (d: string) => days.get(d)?.map((e) => e.title);
  assert.deepEqual([...days.keys()].sort(), ["2026-12-02", "2026-12-03", "2026-12-04"]);
  assert.deepEqual(titles("2026-12-02"), ["Trip", "Dentist"]);
  assert.deepEqual(titles("2026-12-03"), ["Trip", "Late"]);
  assert.deepEqual(titles("2026-12-04"), ["Late"]);

  const late = days.get("2026-12-03")![1];
  assert.equal(eventTimeText(days.get("2026-12-02")![0], "2026-12-02", LA, "en-US"), "All day");
  assert.equal(eventTimeText(days.get("2026-12-02")![1], "2026-12-02", LA, "en-US").replace(/\s/g, " "), "9:30 AM – 10:00 AM");
  assert.equal(eventTimeText(late, "2026-12-03", LA, "en-US").replace(/\s/g, " "), "From 11:00 PM");
  assert.equal(eventTimeText(late, "2026-12-04", LA, "en-US").replace(/\s/g, " "), "Until 1:00 AM");
});

test("Upcoming shows each day's events before its to-dos: every day for a week, later only days with to-dos", () => {
  const e = (title: string) => eventsOf([ev({ title, startMs: 1, endMs: 2 })], new Map())[0];
  const events = new Map([
    ["2026-11-30", [e("Today's")]],
    ["2026-12-02", [e("Wednesday")]],
    ["2026-12-07", [e("A week on")]],
    ["2026-12-20", [e("Far, alone")]],
    ["2026-12-21", [e("Far, with a to-do")]],
  ]);
  const todos = [todo({ title: "Buy paint", when: "2026-12-02" }), todo({ title: "Plant bulbs", when: "2026-12-21" })];
  const rows = rowsFor(view("upcoming"), todos, [], TODAY, events);
  const text = rows.map((r) => (r.kind === "heading" ? `# ${r.key}` : r.kind === "event" ? `@ ${r.event.title}` : r.kind === "todo" ? r.todo.title : ""));
  assert.deepEqual(text, [
    "# 2026-12-02",
    "@ Wednesday",
    "Buy paint",
    "# 2026-12-07",
    "@ A week on",
    "# 2026-12-21",
    "@ Far, with a to-do",
    "Plant bulbs",
  ]);
  // Events can't be dragged: rowMove ignores them.
  assert.deepEqual(rowMove(rows, 1, 2), []);
  // Without events, Upcoming is as it was.
  assert.deepEqual(rowsFor(view("upcoming"), todos, [], TODAY).filter((r) => r.kind === "event"), []);
});
