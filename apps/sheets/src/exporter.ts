// Save as CSV…: write the sheet to a file on a USB drive. One that's there already is
// never written over.

import { button, dialog, each, hstack, icon, label, request, signal, textField, untrack, vstack, type DrivesResult, type UiNode, type UsbDrive } from "moxonkit";
import { fileName } from "./csv.ts";

export interface Exporter {
  /** Ask where to put a file for the sheet called `title`; `text` is what it's to say. */
  open: (title: string, text: () => string) => void;
  node: UiNode;
}

export function exporter(): Exporter {
  const [shown, setShown] = signal(false);
  const [drives, setDrives] = signal<UsbDrive[] | null>(null);
  const [name, setName] = signal("");
  const [busy, setBusy] = signal(false);
  const [problem, setProblem] = signal("");
  const [done, setDone] = signal("");
  let text = () => "";
  const nameOf = (d: UsbDrive) => d.label ?? "USB drive";

  const look = () => {
    setProblem("");
    request<DrivesResult>("import", "drives").then((r) => setDrives(r.drives), (e: Error) => setProblem(e.message));
  };
  const save = async (drive: UsbDrive) => {
    if (untrack(busy)) return;
    setBusy(true);
    setProblem("");
    const file = fileName(untrack(name));
    try {
      await request("import", "save_text", { serial: drive.serial, name: file, text: text() }, { timeoutMs: 60_000 });
      setDone(`“${file}” is on ${drive.label ?? "the USB drive"}.`);
    } catch (e) {
      setProblem(`Couldn't save it: ${(e as Error).message}`);
    } finally {
      setBusy(false);
    }
  };
  const close = () => {
    if (!untrack(busy)) setShown(false);
  };
  const node = dialog(
    { hidden: () => !shown(), onCancel: close, gap: 14, padding: 20, w: 440 },
    label({ text: () => (done() ? "Saved as CSV" : "Save as CSV"), size: 18, weight: "bold" }),
    label({ text: done, max_w: 400, hidden: () => done() === "" }),
    vstack(
      { gap: 14, hidden: () => done() !== "" },
      label({ text: "Other spreadsheets can open the file. It has what the cells come to, without the formulas, colours or widths.", color: "$muted", max_w: 400 }),
      textField({ value: name, onChange: setName }),
      label({ text: "Plug in a USB drive to save to.", hidden: () => drives()?.length !== 0 }),
      each(
        () => drives() ?? [],
        (d) => d.serial,
        (d) => hstack({ gap: 10, align: "center" }, icon({ name: "usb", size: 16, color: "$muted" }), label({ text: () => nameOf(d()), grow: 1, truncate: true }), button({ label: "Save Here", class: "primary", onClick: () => void save(d()) })),
        { gap: 8 },
      ),
    ),
    label({ text: () => problem() || "Saving…", class: () => (problem() ? "err" : ""), max_w: 400, hidden: () => problem() === "" && !busy() }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Look Again", onClick: look, hidden: () => done() !== "" || (drives()?.length ?? 1) > 0 }),
      button({ label: () => (done() ? "Done" : "Cancel"), onClick: close }),
    ),
  );
  return {
    open: (title, says) => {
      text = says;
      setDrives(null);
      setName(fileName(title));
      setDone("");
      setShown(true);
      look();
    },
    node,
  };
}
