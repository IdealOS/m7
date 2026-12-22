// Export…: write every login to a file on a USB drive, for another password
// manager. The file isn't locked, so the vault's passphrase is asked for first:
// the vault is locked, and the system's own prompt opens it again.

import {
  button,
  dialog,
  each,
  hstack,
  icon,
  label,
  request,
  signal,
  type DrivesResult,
  type SavedLogin,
  type SavedLoginsResult,
  type UiNode,
  type UsbDrive,
} from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";
import { toChromeCsv } from "./exports.ts";
import { exportName } from "./importing.ts";
import { SERVICE } from "./logins.ts";

/** As long as the person takes to type the passphrase. */
const TYPING = { timeoutMs: 5 * 60_000 };

export interface Exporter {
  open: () => void;
  node: UiNode;
}

/** `askPassphrase` shows the system's prompt, and says whether the vault is open after it. */
export function exporter(askPassphrase: (options: { timeoutMs: number }) => Promise<boolean>): Exporter {
  const [shown, setShown] = signal(false);
  const [drives, setDrives] = signal<UsbDrive[] | null>(null);
  const [busy, setBusy] = signal("");
  const [problem, setProblem] = signal("");
  const [done, setDone] = signal("");

  const look = async () => {
    setProblem("");
    try {
      setDrives((await request<DrivesResult>("import", "drives")).drives);
    } catch (err) {
      setProblem((err as Error).message);
    }
  };
  const save = async (drive: UsbDrive) => {
    if (busy()) return;
    setProblem("");
    setBusy("Waiting for your passphrase…");
    try {
      await request(SERVICE, "lock");
      if (!(await askPassphrase(TYPING))) {
        setProblem("Nothing was exported: the passphrase wasn't given.");
        return;
      }
      setBusy("Exporting…");
      const { entries } = await request<SavedLoginsResult>(SERVICE, "list");
      const logins: SavedLogin[] = [];
      for (const { id } of entries) logins.push(await request<SavedLogin>(SERVICE, "get", { id }));
      const name = exportName(new Date());
      await request("import", "save_text", { serial: drive.serial, name, text: toChromeCsv(logins) }, { timeoutMs: 60_000 });
      const codes = logins.filter((l) => l.otp).length;
      setDone(
        `${countText(logins.length, "password is", "passwords are")} in “${name}” on ${drive.label ?? "the USB drive"}.` +
          (codes > 0 ? ` ${countText(codes, "one-time-code setup isn't", "one-time-code setups aren't")} in it: the format has no place for them.` : ""),
      );
    } catch (err) {
      setProblem(`Couldn't export them: ${(err as Error).message}`);
    } finally {
      setBusy("");
    }
  };

  const close = () => {
    if (!busy()) setShown(false);
  };
  const node = dialog(
    { hidden: () => !shown(), onCancel: close, gap: 14, padding: 20, w: 460 },
    label({ text: () => (done() ? "Passwords exported" : "Export passwords"), size: 18, weight: "bold" }),
    label({ text: done, max_w: 420, hidden: () => done() === "" }),
    label({
      text: "Anyone who opens the file can read every password in it. Delete it as soon as you've used it.",
      class: "err",
      max_w: 420,
    }),
    label({
      text: () =>
        drives()?.length === 0
          ? "Plug in a USB drive to export to."
          : "Choose a USB drive. You'll be asked for your passphrase, and every login goes into a .csv file other password managers can import.",
      max_w: 420,
      hidden: () => done() !== "" || drives() === null,
    }),
    each(
      () => (done() ? [] : (drives() ?? [])),
      (d) => d.serial,
      (d) =>
        hstack(
          { gap: 10, align: "center" },
          icon({ name: "usb", size: 16, color: "$muted" }),
          label({ text: () => d().label ?? "USB drive", grow: 1, truncate: true }),
          button({ label: "Export Here", onClick: () => void save(d()) }),
        ),
      { gap: 8 },
    ),
    label({ text: () => problem() || busy(), class: () => (problem() ? "err" : ""), max_w: 420, hidden: () => problem() === "" && busy() === "" }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Look Again", onClick: () => void look(), hidden: () => done() !== "" || drives()?.length !== 0 }),
      button({ label: () => (done() ? "Done" : "Cancel"), onClick: close }),
    ),
  );

  return {
    open: () => {
      setDrives(null);
      setProblem("");
      setDone("");
      setShown(true);
      void look();
    },
    node,
  };
}
