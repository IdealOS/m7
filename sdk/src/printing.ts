// Printing, through the `print` service (it needs the `service:print` grant). An
// app hands over a document, a PDF (`Document`) or a picture (`Image`), or what it
// shows that has no pages of its own, as HTML or text (`PrintPage`), and the system shows the user its print dialog: which printer, how many copies, which
// pages. The app can't print by itself, or see or change what they choose.
//
//   await printing.print(doc);          // the dialog; resolves once they've answered
//   await printing.print({ title: "Shopping", text: "Milk\nEggs" });
//   printing.status()                   // a node: how the app's jobs are going
//
// They may save a page as a PDF there instead, which goes with their documents.
//
// printd has the job after that, so the app may close its window or quit.

import { request, stream } from "./bus.ts";
import { after, logError } from "./env.ts";
import { progressBar } from "./progress.ts";
import { MAX_COPIES, PRINT_SERVICE } from "./protocol.ts";
import type { AskToPrintParams, AskToPrintResult, PrintCell, PrintDrawing, PrintJob, PrintJobs, PrintLine, PrintPage, PrintSides, PrintTable } from "./protocol.ts";
import { effect, onCleanup, signal, untrack } from "./signals.ts";
import { button, each, hstack, isCommand, label, vstack, type KeyEvent, type UiNode } from "./ui.ts";

export { MAX_COPIES };
export type { PrintCell, PrintDrawing, PrintLine, PrintPage, PrintSides, PrintTable };

/** How long the dialog may wait for the user (as long as printd waits). */
const DIALOG_TIMEOUT_MS = 10 * 60 * 1000;
/** How long `status` says a job is done. */
const DONE_FOR_MS = 5_000;
/** The height of a row of `status`, in logical pixels. */
export const STATUS_ROW = 44;
/** What the user saved as a PDF lately, for `status` to say. */
const [saves, setSaves] = signal<{ id: number; title: string }[]>([]);
let lastSave = 0;

function noteSaved(title: string): void {
  const id = ++lastSave;
  setSaves([...untrack(saves), { id, title: title.trim() || "Untitled" }]);
  after(DONE_FOR_MS, () => setSaves(untrack(saves).filter((s) => s.id !== id)));
}

/** How long before listening again, if printd stopped. */
const AGAIN_AFTER_MS = 5_000;

/**
 * Show the print dialog for `what`: a document's id, or a page. A page is `html` (a
 * tree, with its `images` and `firstParty`, as an `html` node takes it) or plain
 * `text`; the system splits it into pages of the paper chosen, between lines, pictures
 * and table rows. With a `heading`, its title and those lines are printed above it.
 * A spreadsheet is a `table` instead: cells in rows and columns, with the first of them on
 * every page if you like.
 *
 * `sides` is what the dialog starts with, for something made to be printed on both:
 * `"long"` if the paper turns over its long edge, `"short"` if over its short one. The
 * user can choose otherwise, and a printer that can't starts with one side.
 *
 * Resolves with the job's id once the
 * user has pressed Print, or undefined if they cancelled, or saved a page as a PDF
 * instead (`status` says so). Rejects with the error's
 * `code`: `permission_denied` (the app may not read the document, or has no
 * `service:print`), `limit_exceeded` (its dialog is already showing), `unprintable`
 * (the page is too long, or isn't one), `not_saved` (the user chose to save it as a
 * PDF, and that failed).
 */
export async function print(what: string | PrintPage, { sides }: { sides?: PrintSides } = {}): Promise<number | undefined> {
  const params: AskToPrintParams = { ...(typeof what === "string" ? { doc: what } : { page: what }), ...(sides ? { sides } : {}) };
  const answer = await request<AskToPrintResult>(PRINT_SERVICE, "ask", params, { timeoutMs: DIALOG_TIMEOUT_MS });
  if (answer.saved && typeof what !== "string") noteSaved(what.title);
  return answer.job ?? undefined;
}

/** Whether a key an `onKey` node heard is Command-P, or Ctrl-P.
 *
 * @deprecated Declare the `print` action (`openWindow`'s `actions`) instead. */
export function isPrintKey(e: KeyEvent): boolean {
  return isCommand(e, "p");
}

/** Stop job `job`: a sheet or two may still come out. */
export async function cancel(job: number): Promise<void> {
  await request(PRINT_SERVICE, "cancel", { job });
}

/** Whether nothing more will happen to a job. */
export function isOver(job: PrintJob): boolean {
  return job.state === "done" || job.state === "cancelled" || job.state === "failed";
}

/** How a job is going, in words. */
export function jobText(job: PrintJob): string {
  const title = `“${job.title}”`;
  const on = ` on ${job.printerName}`;
  switch (job.state) {
    case "waiting":
      return `${title} is waiting to print${on}`;
    case "sending":
    case "printing": {
      if (job.problem) return `${title} is held up${on}: ${job.problem}`;
      const page = job.state === "sending" && job.pages > 1 ? `, page ${Math.min(job.sent + 1, job.pages)} of ${job.pages}` : "";
      return `Printing ${title}${on}${page}`;
    }
    case "cancelling":
      return `Cancelling ${title}…`;
    case "cancelled":
      return `${title} was cancelled`;
    case "done":
      return `Printed ${title}${on}`;
    case "failed":
      return `${title} didn't print: ${job.error ?? "something went wrong"}`;
  }
}

/** The jobs the app may see, its own (or everyone's, with the `printers` grant),
 * oldest first, for as long as the node or window it's called in lasts. */
export function watchJobs(): () => PrintJob[] {
  const [jobs, setJobs] = signal<PrintJob[]>([]);
  let stop = () => {};
  let wait = () => {};
  let here = true;
  const listen = () => {
    stop = stream<PrintJobs>(PRINT_SERVICE, "watch", null, (p) => setJobs(p.jobs), (e) => {
      if (!here) return;
      setJobs([]);
      // Not granted won't change by asking again.
      if (e?.code === "permission_denied") logError("printing: the app has no service:print grant");
      else wait = after(AGAIN_AFTER_MS, listen);
    });
  };
  listen();
  onCleanup(() => {
    here = false;
    wait();
    stop();
  });
  return jobs;
}

/** One job: how it's going, and a button to cancel it. */
export function jobRow(job: () => PrintJob, dismiss?: () => void): UiNode {
  const going = () => !isOver(job());
  return hstack(
    { gap: 10, align: "center" },
    vstack(
      { grow: 1, gap: 4 },
      label({ text: () => jobText(job()), size: 13, color: () => (job().state === "failed" || (going() && job().problem) ? "$danger" : "$text"), truncate: true }),
      progressBar({
        value: () => ({ done: job().sent, ...(job().pages > 0 ? { total: job().pages } : {}) }),
        text: false,
        thickness: 4,
        hidden: () => job().state !== "sending" || Boolean(job().problem),
      }),
    ),
    button({
      label: "Cancel",
      hidden: () => !going() || job().state === "cancelling",
      onClick: () => void cancel(job().id).catch((e: Error) => logError("couldn't cancel a print job:", e)),
    }),
    button({ label: "Dismiss", hidden: () => going() || dismiss === undefined, onClick: () => dismiss?.() }),
  );
}

/**
 * How the app's print jobs are going: a row for each, with its progress, what's
 * holding it up ("out of paper") and a Cancel button. A job that's done goes after a
 * moment, and one that failed when the user dismisses it. A page saved as a PDF
 * says so for a moment too. With none, it takes no room;
 * each row is `STATUS_ROW` high, and `onRows` hears how many there are, for a view
 * that has to make room itself. Its class is `printing`, for a background where it
 * needs one.
 */
export function status(onRows?: (rows: number) => void): UiNode {
  const jobs = watchJobs();
  // Those seen going, so that old ones don't show when a window opens.
  const going = new Set<number>();
  const leaving = new Set<number>();
  const [gone, setGone] = signal<ReadonlySet<number>>(new Set());
  const drop = (id: number) => setGone(new Set([...untrack(gone), id]));
  const waits: (() => void)[] = [];
  onCleanup(() => waits.forEach((stop) => stop()));
  const shown = () =>
    jobs().filter((job) => {
      if (!isOver(job)) {
        going.add(job.id);
        return true;
      }
      if (!going.has(job.id) || gone().has(job.id) || job.state === "cancelled") return false;
      if (job.state === "done" && !leaving.has(job.id)) {
        leaving.add(job.id);
        waits.push(after(DONE_FOR_MS, () => drop(job.id)));
      }
      return true;
    });
  const rows = () => shown().length + saves().length;
  if (onRows) effect(() => onRows(rows()));
  return vstack(
    { hidden: () => rows() === 0, class: "printing" },
    each(
      shown,
      (job) => String(job.id),
      (job) =>
        vstack(
          { h: STATUS_ROW, padding: [0, 12], justify: "center" },
          jobRow(job, () => drop(job().id)),
        ),
    ),
    each(
      saves,
      (save) => String(save.id),
      (save) =>
        vstack(
          { h: STATUS_ROW, padding: [0, 12], justify: "center" },
          label({ text: () => `Saved “${save().title}” as a PDF, with your documents`, size: 13, truncate: true }),
        ),
    ),
  );
}
