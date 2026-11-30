// The composer: a dialog for a new message, a reply or a forward. It edits a
// draft; Send puts it in the outbox (an `Email` document maild sends), and the
// dialog closes. The thread shows it as sending until Gmail has it.

import { button, dialog, each, hstack, label, signal, textArea, textControl, textField, vstack, type UiNode } from "@idealos/sdk";
import type { Draft } from "./mail.ts";

export interface ComposeProps {
  draft: () => Draft | null;
  setDraft: (d: Draft | null) => void;
  /** Put the draft in the outbox: what's wrong with it, or "" once it's there. */
  send: (d: Draft) => Promise<string>;
}

export function composer(props: ComposeProps): UiNode {
  const close = () => props.setDraft(null);
  return dialog(
    { hidden: () => props.draft() === null, onCancel: close, gap: 10, padding: 20, w: 640 },
    // Built afresh for each draft, so its fields start from it.
    each(
      () => (props.draft() ? [props.draft()!.title + (props.draft()!.replyTo ?? "")] : []),
      (k) => k,
      () => form(props, close),
    ),
  );
}

function form(props: ComposeProps, close: () => void): UiNode {
  const edit = (patch: Partial<Draft>) => {
    const d = props.draft();
    if (d) props.setDraft({ ...d, ...patch });
  };
  const [problem, setProblem] = signal("");
  const [sending, setSending] = signal(false);
  const send = () => {
    const d = props.draft();
    if (!d || sending()) return;
    setSending(true);
    void props.send(d).then((wrong) => {
      setSending(false);
      if (wrong) setProblem(wrong);
      else close();
    });
  };
  // A new message starts in To; a reply in the text, above the quote.
  const to = textControl();
  const body = textControl();
  setTimeout(() => {
    if (props.draft()?.replyTo) {
      body.focus();
      body.select(0);
    } else to.focus();
  }, 0);

  const row = (text: string, field: UiNode) => hstack({ gap: 10, align: "center" }, label({ text, w: 60, color: "$muted" }), field);
  return vstack(
    { gap: 10 },
    label({ text: () => props.draft()?.title ?? "", size: 18, weight: "bold" }),
    row("To", textField({ control: to, value: () => props.draft()?.to ?? "", onChange: (v) => edit({ to: v }), grow: 1 })),
    row("Cc", textField({ value: () => props.draft()?.cc ?? "", onChange: (v) => edit({ cc: v }), grow: 1 })),
    row("Subject", textField({ value: () => props.draft()?.subject ?? "", onChange: (v) => edit({ subject: v }), grow: 1 })),
    textArea({ control: body, value: () => props.draft()?.text ?? "", onChange: (v) => edit({ text: v }), h: 320 }),
    label({ text: problem, class: "err", hidden: () => problem() === "" }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: close }),
      button({ icon: "send", label: () => (sending() ? "Sending…" : "Send"), class: "primary", onClick: send }),
    ),
  );
}
