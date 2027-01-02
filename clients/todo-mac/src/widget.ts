// The iPhone's widgets. They run apart from the app and can't read its database, so the
// window gives them the little they show whenever it changes: the first open to-dos of
// three lists, for today and the days after, as a widget's next day comes whether or not
// the app is opened. A to-do tapped in one is opened here.
//
// gen/apple/Shared/WidgetTasks.swift reads what's made here.

import { useEffect, useRef } from "react";
import { addDays, isOpen, todosIn } from "../../../apps/todo/src/todo.ts";
import type { Day, Project, Todo } from "../../../apps/todo/src/todo.ts";
import type { Backend } from "./backend.ts";

/** The lists a widget can show. */
export const WIDGET_LISTS = ["today", "inbox", "anytime"] as const;
export type WidgetList = (typeof WIDGET_LISTS)[number];

/** Days a widget is given, with today. After them it stays at the last. */
export const WIDGET_DAYS = 7;
/** To-dos of a list that it's given: as many as the largest shows. */
export const WIDGET_TODOS = 10;
/** Characters of a title that it's given: more than fit on its line. */
const TITLE_CHARS = 120;

export interface WidgetTodo {
  title: string;
  project?: string;
  deadline?: Day;
}

/** The ids of a list's first to-dos, and how many it has in all. */
export interface WidgetListing {
  count: number;
  first: string[];
}

export type WidgetDay = { day: Day } & Record<WidgetList, WidgetListing>;

export interface WidgetTasks {
  days: WidgetDay[];
  /** Those the days name, by id. */
  todos: Record<string, WidgetTodo>;
}

/** What was tapped in a widget: a to-do, or only its list. */
export interface WidgetTap {
  list: WidgetList;
  todo?: string;
}

const short = (title: string) => {
  const chars = [...title.trim()];
  return chars.length > TITLE_CHARS ? `${chars.slice(0, TITLE_CHARS).join("")}…` : chars.join("");
};

export function widgetTasks(all: Todo[], projects: Project[], today: Day): WidgetTasks {
  const open = all.filter(isOpen);
  const todos: Record<string, WidgetTodo> = {};
  const listing = (kind: WidgetList, day: Day): WidgetListing => {
    const items = todosIn(open, { kind }, day);
    const first = items.slice(0, WIDGET_TODOS);
    for (const t of first) {
      const project = projects.find((p) => p.id === t.project)?.title;
      todos[t.id] = {
        title: short(t.title) || "New To-Do",
        ...(project ? { project: short(project) } : {}),
        ...(t.deadline ? { deadline: t.deadline } : {}),
      };
    }
    return { count: items.length, first: first.map((t) => t.id) };
  };
  const days = Array.from({ length: WIDGET_DAYS }, (_, n) => {
    const day = addDays(today, n);
    return { day, today: listing("today", day), inbox: listing("inbox", day), anytime: listing("anytime", day) };
  });
  return { days, todos };
}

/** Keeps the widgets showing these to-dos, once they're `loaded`. */
export function useWidgets(backend: Backend, loaded: boolean, todos: Todo[], projects: Project[], today: Day): void {
  const tasks = loaded && backend.hasWidgets ? JSON.stringify(widgetTasks(todos, projects, today)) : null;
  useEffect(() => {
    // They show what they did before. The next change tries again.
    if (tasks !== null) backend.showInWidgets(tasks).catch(() => {});
  }, [backend, tasks]);
}

/** Calls `onTap` for what was tapped in a widget, also if that started the app. */
export function useWidgetTaps(backend: Backend, onTap: (tap: WidgetTap) => void): void {
  const tapped = useRef(onTap);
  useEffect(() => {
    tapped.current = onTap;
  });
  useEffect(() => {
    if (!backend.hasWidgets) return;
    const take = () =>
      void backend.widgetTap().then(
        (tap) => tap && tapped.current(tap),
        () => {},
      );
    take();
    return backend.onWidgetTap(take);
  }, [backend]);
}
