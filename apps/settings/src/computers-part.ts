// The Mouse section's last part: the user's other computers, whose mouse and
// keyboard may control this one (computersd).

import { button, COMPUTERS_SERVICE, each, hstack, label, request, signal, stream, toggle, vstack, type LendingComputer, type ComputersStatus, type UiNode } from "@idealos/sdk";
import { computerLine, computersLine } from "./computers.ts";

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

const muted = (text: string | (() => string)) => label({ text, color: "$muted", size: 13 });

export function computersPart(): UiNode {
  const [status, setStatus] = signal<ComputersStatus | null>(null);
  const [message, setMessage] = signal("");
  stream<ComputersStatus>(COMPUTERS_SERVICE, "watch", null, setStatus, (e) => e && setMessage(errorText(e)));
  const ask = async (method: string, params: unknown) => {
    setMessage("");
    try {
      setStatus(await request<ComputersStatus>(COMPUTERS_SERVICE, method, params));
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const row = (c: () => LendingComputer) =>
    hstack(
      { gap: 10, align: "center", padding: [5, 0] },
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => c().name, size: 14 }),
        muted(() => computerLine(c())),
      ),
      button({
        label: "Allow",
        class: "primary",
        hidden: () => c().allowed,
        onClick: () => void ask("allow", { key: c().key }),
      }),
      button({ label: "Remove", onClick: () => void ask("remove", { key: c().key }) }),
    );
  return vstack(
    { gap: 10, padding: [12, 0, 0, 0] },
    label({ text: "Other computers", weight: "bold", size: 14 }),
    toggle({
      label: "Let my other computers control this one",
      checked: () => status()?.on ?? false,
      onChange: (on) => void ask("set", { on }),
    }),
    muted(() => computersLine(status())),
    vstack({ gap: 10, hidden: () => !status()?.on }, each(() => status()?.computers ?? [], (c) => c.key, row)),
    label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" }),
  );
}
