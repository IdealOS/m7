// The Printers section: the printers on the network, which one is the default,
// what's wrong with any of them, and every app's print jobs.

import {
  button,
  db,
  each,
  effect,
  hstack,
  label,
  PRINT_DEFAULT_KEY,
  PRINT_SERVICE,
  printing,
  request,
  signal,
  untrack,
  vstack,
  type DefaultPrinter,
  type PrinterDetails,
  type PrinterInfo,
  type PrintersResult,
  type UiNode,
} from "moxonkit";
import { aboutLine, jobsShown, missingLine, stateLine, summary, type Checked } from "./printers-text.ts";
import { live } from "./live.ts";

export function printersSection(shown: () => boolean): UiNode {
  const [found, setFound] = signal<PrintersResult | null>(null);
  const [looking, setLooking] = signal(false);
  const [message, setMessage] = signal("");
  // What each printer says of itself, by id, as it answers.
  const [checked, setChecked] = signal<ReadonlyMap<string, Checked>>(new Map());
  const setting = live({ type: "Setting", where: { key: PRINT_DEFAULT_KEY } });
  const jobs = printing.watchJobs();

  const check = async (p: PrinterInfo) => {
    let says: Checked;
    try {
      says = await request<PrinterDetails>(PRINT_SERVICE, "printer", { printer: p.id });
    } catch {
      says = "unreachable";
    }
    setChecked(new Map([...untrack(checked), [p.id, says]]));
  };
  const look = async () => {
    if (untrack(looking)) return;
    setLooking(true);
    setMessage("");
    try {
      const result = await request<PrintersResult>(PRINT_SERVICE, "printers");
      setFound(result);
      for (const p of result.printers) if (p.usable) void check(p);
    } catch (e) {
      setMessage(`Couldn't look for printers: ${e instanceof Error ? e.message : String(e)}`);
    }
    setLooking(false);
  };
  effect(() => {
    if (shown()) untrack(() => void look());
  });
  const makeDefault = async (p: PrinterInfo) => {
    const value: DefaultPrinter = { id: p.id, name: p.name };
    try {
      const doc = setting()[0];
      if (doc) await db.update(doc.id, { value });
      else await db.put("Setting", { key: PRINT_DEFAULT_KEY, value });
      setFound(await request<PrintersResult>(PRINT_SERVICE, "printers"));
    } catch (e) {
      setMessage(`Couldn't change the default printer: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const muted = (text: () => string) => label({ text, color: "$muted", size: 13, hidden: () => text() === "" });
  const printer = (p: () => PrinterInfo): UiNode => {
    const state = () => stateLine(p(), checked().get(p().id));
    return hstack(
      { gap: 12, align: "center" },
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => p().name, weight: "bold", truncate: true }),
        muted(() => aboutLine(p())),
        label({ text: () => state().text, size: 13, color: () => (state().bad ? "$danger" : "$muted") }),
      ),
      label({ text: "Default", color: "$muted", size: 13, hidden: () => !p().default }),
      button({ label: "Make default", hidden: () => p().default || !p().usable, onClick: () => void makeDefault(p()) }),
    );
  };
  return vstack(
    { gap: 12, hidden: () => !shown() },
    label({ text: "Printers", size: 18, weight: "bold" }),
    hstack(
      { gap: 12, align: "center" },
      label({ text: () => summary(found(), looking()), color: "$muted", size: 13, grow: 1 }),
      button({ label: "Look again", hidden: looking, onClick: () => void look() }),
    ),
    muted(message),
    muted(() => missingLine(found())),
    each(() => found()?.printers ?? [], (p) => p.id, printer, { gap: 14 }),
    label({ text: "Printing", weight: "bold", size: 14, hidden: () => jobsShown(jobs()).length === 0 }),
    each(() => jobsShown(jobs()), (job) => String(job.id), (job) => printing.jobRow(job), { gap: 10 }),
    label({
      text: "Printers that support AirPrint or IPP Everywhere, on the same network as this device, are found by themselves. Nothing needs installing.",
      color: "$muted",
      size: 13,
    }),
  );
}
