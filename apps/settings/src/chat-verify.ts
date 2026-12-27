// The dialog that shows this device is the user's own, to a chat network with encrypted
// conversations: by comparing emoji with another device, or with a recovery key.

import { button, CHAT_SERVICE_PREFIX, dialog, eachInRow, hstack, label, request, signal, stream, textField, vstack, type ChatVerifyEmoji, type ChatVerifyEvent, type Doc, type UiNode } from "@idealos/sdk";
import { verifyFailed } from "./chat-text.ts";

const errorText = (e: unknown) => verifyFailed((e as { code?: string }).code ?? "", e instanceof Error ? e.message : String(e));

/** The dialog, and what opens it for an account. */
export function verifyDialog(): { node: UiNode; open: (account: Doc) => void } {
  const [account, setAccount] = signal<Doc | null>(null);
  // Null until the other device has accepted.
  const [emoji, setEmoji] = signal<readonly ChatVerifyEmoji[] | null>(null);
  const [answered, setAnswered] = signal(false);
  const [key, setKey] = signal("");
  const [checking, setChecking] = signal(false);
  const [problem, setProblem] = signal("");
  let giveUp: (() => void) | null = null;

  const service = (a: Doc) => `${CHAT_SERVICE_PREFIX}${String(a.data.service)}`;
  const close = () => {
    giveUp?.();
    giveUp = null;
    setAccount(null);
  };
  const ask = (a: Doc) => {
    giveUp?.();
    setEmoji(null);
    setAnswered(false);
    setProblem("");
    giveUp = stream<ChatVerifyEvent>(service(a), "verify", { account: a.id }, (e) => setEmoji(e.compare.emoji), (e) => {
      giveUp = null;
      if (!e) return close();
      setEmoji(null);
      setProblem(errorText(e));
    });
  };
  const open = (a: Doc) => {
    setKey("");
    setChecking(false);
    setAccount(a);
    ask(a);
  };
  const answer = (same: boolean) => {
    const a = account();
    if (!a) return;
    setAnswered(true);
    request(service(a), "verify_answer", { account: a.id, same }).catch((e) => setProblem(errorText(e)));
  };
  const useKey = () => {
    const a = account();
    if (!a || checking()) return;
    if (key().trim() === "") return setProblem("Type the account's recovery key.");
    setProblem("");
    setChecking(true);
    request(service(a), "recover", { account: a.id, key: key() })
      .then(
        () => account()?.id === a.id && close(),
        (e) => setProblem(errorText(e)),
      )
      .finally(() => setChecking(false));
  };

  const muted = (text: string | (() => string)) => label({ text, color: "$muted", size: 13 });
  const node = dialog(
    { hidden: () => account() === null, onCancel: close, gap: 12, padding: 20, w: 460 },
    label({ text: "Verify this device", size: 18, weight: "bold" }),
    vstack(
      { gap: 10, hidden: () => emoji() !== null },
      label({ text: "On another device that's signed in to this account, accept the request to verify." }),
      muted("Or type the account's recovery key. It's used once, and not kept."),
      hstack(
        { gap: 8, align: "center" },
        textField({
          placeholder: "Recovery key",
          secret: true,
          value: key,
          onChange: (v) => {
            setKey(v);
            setProblem("");
          },
          onSubmit: useKey,
          grow: 1,
        }),
        button({ label: () => (checking() ? "Checking…" : "Use key"), onClick: useKey }),
      ),
    ),
    vstack(
      { gap: 14, hidden: () => emoji() === null },
      label({ text: "Does your other device show the same emoji, in the same order?" }),
      eachInRow(
        () => (emoji() ?? []).map((e, at) => ({ ...e, at })),
        (e) => String(e.at),
        (e) => vstack({ gap: 4, align: "center", w: 88 }, label({ text: () => e().symbol, size: 30 }), muted(() => e().name)),
        { gap: 12, wrap: true, justify: "center" },
      ),
    ),
    label({ text: problem, color: "$danger", size: 13, hidden: () => problem() === "" }),
    hstack(
      { gap: 8, align: "center", justify: "end" },
      vstack({ grow: 1, hidden: () => !answered() || problem() !== "" }, muted("Waiting for the other device…")),
      button({ label: "Cancel", onClick: close }),
      button({ label: "Ask again", hidden: () => emoji() !== null || problem() === "", onClick: () => ((a) => a && ask(a))(account()) }),
      button({ label: "They're different", hidden: () => emoji() === null || answered(), onClick: () => answer(false) }),
      button({ label: "They're the same", class: "primary", hidden: () => emoji() === null || answered(), onClick: () => answer(true) }),
    ),
  );
  return { node, open };
}
