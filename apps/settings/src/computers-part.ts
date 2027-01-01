// The user's other computers (computersd): the Mouse section's last part, for those whose
// mouse and keyboard may control this one, and the Chat section's, for the Mac whose
// messages are shown there.

import {
  button,
  COMPUTERS_SERVICE,
  dialog,
  each,
  hstack,
  label,
  request,
  signal,
  onCleanup,
  stream,
  toggle,
  vstack,
  type ComputerPermission,
  type ComputersStatus,
  type LendingComputer,
  type UiNode,
} from "moxonkit";
import { computerLine, computersLine, controllers, messagesLine, messengerLine, messengers } from "./computers.ts";

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

const muted = (text: string | (() => string)) => label({ text, color: "$muted", size: 13 });

/** The status, followed, and how to change it. */
function computers() {
  const [status, setStatus] = signal<ComputersStatus | null>(null);
  const [message, setMessage] = signal("");
  onCleanup(stream<ComputersStatus>(COMPUTERS_SERVICE, "watch", null, setStatus, (e) => e && setMessage(errorText(e))));
  const ask = async (method: string, params: unknown) => {
    setMessage("");
    try {
      setStatus(await request<ComputersStatus>(COMPUTERS_SERVICE, method, params));
    } catch (e) {
      setMessage(errorText(e));
    }
  };
  const problem = label({ text: message, color: "$danger", size: 13, hidden: () => message() === "" });
  return { status, ask, problem };
}

/** The computers that asked for `permission`, each with a button to allow it and one to take that back. */
function list(
  rows: () => LendingComputer[],
  permission: ComputerPermission,
  line: (c: LendingComputer) => string,
  ask: (method: string, params: unknown) => Promise<void>,
  remove: (c: LendingComputer) => void,
): UiNode {
  return each(
    rows,
    (c) => c.key,
    (c) =>
      hstack(
        { gap: 10, align: "center", padding: [5, 0] },
        vstack(
          { gap: 2, grow: 1 },
          label({ text: () => c().name, size: 14 }),
          muted(() => line(c())),
        ),
        button({
          label: "Allow",
          class: "primary",
          hidden: () => c()[permission] === true,
          onClick: () => void ask("allow", { key: c().key, permission }),
        }),
        button({ label: "Remove", onClick: () => remove(c()) }),
      ),
  );
}

export function computersPart(): UiNode {
  const { status, ask, problem } = computers();
  return vstack(
    { gap: 10, padding: [12, 0, 0, 0] },
    label({ text: "Other computers", weight: "bold", size: 14 }),
    toggle({
      label: "Let my other computers control this one",
      checked: () => status()?.on ?? false,
      onChange: (on) => void ask("set", { on }),
    }),
    muted(() => computersLine(status())),
    vstack(
      { gap: 10, hidden: () => !status()?.on },
      list(() => controllers(status()), "control", computerLine, ask, (c) => void ask("remove", { key: c.key, permission: "control" })),
    ),
    problem,
  );
}

/** Taking a Mac's messages off this device: what's asked first, and the request that does it. */
interface Taking {
  title: string;
  method: string;
  params: unknown;
}

export function messagesPart(): UiNode {
  const { status, ask, problem } = computers();
  const [taking, setTaking] = signal<Taking | null>(null);
  const has = () => messengers(status()).some((c) => c.messages);
  const set = (messages: boolean) => {
    if (messages || !has()) void ask("set", { messages });
    else setTaking({ title: "Turn off messages from your Mac?", method: "set", params: { messages } });
  };
  const remove = (c: LendingComputer) => {
    const params = { key: c.key, permission: "messages" };
    if (c.messages) setTaking({ title: `Remove ${c.name}?`, method: "remove", params });
    else void ask("remove", params);
  };
  return vstack(
    { gap: 10 },
    toggle({ label: "Show messages from my Mac", checked: () => status()?.messages ?? false, onChange: set }),
    muted(() => messagesLine(status())),
    vstack({ gap: 10, hidden: () => !status()?.messages }, list(() => messengers(status()), "messages", messengerLine, ask, remove)),
    problem,
    dialog(
      { hidden: () => taking() === null, onCancel: () => setTaking(null), gap: 12, padding: 20, w: 420 },
      label({ text: () => taking()?.title ?? "", size: 18, weight: "bold" }),
      label({ text: "Its messages are erased from this device. They stay on the Mac.", color: "$muted" }),
      hstack(
        { gap: 8, justify: "end" },
        button({ label: "Cancel", onClick: () => setTaking(null) }),
        button({
          label: "Erase",
          class: "danger",
          onClick: () => {
            const t = taking();
            setTaking(null);
            if (t) void ask(t.method, t.params);
          },
        }),
      ),
    ),
  );
}
