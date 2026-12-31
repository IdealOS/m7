// The composer: a window for a new message, a reply or a forward. It edits a
// draft; Send puts it in the outbox (an `Email` document maild sends), and the
// window closes. The thread shows it as sending until Gmail has it. Closing a
// window with something written in it asks first. Files picked with Attach (see
// attachdialog.ts), and a picture or files pasted anywhere in it (Command-V or
// Edit ▸ Paste), are sent with it.

import style from "./style.css";
import {
  button,
  dialog,
  each,
  hstack,
  icon,
  label,
  openWindow,
  signal,
  textArea,
  textControl,
  textField,
  untrack,
  vstack,
  type AppWindow,
  type PasteEvent,
  type UiNode,
} from "moxonkit";
import { attachDialog } from "./attachdialog.ts";
import { edited, pastedFiles, sizeText, tooMuch, withFiles, type Draft } from "./mail.ts";

export interface ComposeProps {
  /** The message to start from. */
  draft: Draft;
  /** Put the draft in the outbox: what's wrong with it, or "" once it's there. */
  send: (d: Draft) => Promise<string>;
  /** Start another new message (the new-document action). */
  another: () => void;
}

export async function openComposer(props: ComposeProps): Promise<void> {
  const [draft, setDraft] = signal(props.draft);
  const [asking, setAsking] = signal(false);
  const files = () => draft().attachments ?? [];
  const attaching = attachDialog({ have: files, add: (added) => setDraft((d) => ({ ...d, attachments: withFiles(d.attachments ?? [], added) })) });
  let win: AppWindow | undefined;
  const close = () => win?.close();
  /** Close it, or ask first if that would lose something. Whether it may close now. */
  const mayClose = () => {
    if (!untrack(() => edited(draft(), props.draft))) return true;
    setAsking(true);
    return false;
  };
  const cancel = () => {
    if (mayClose()) close();
  };
  win = await openWindow({ title: props.draft.title, width: 660, height: 520, style, onClose: mayClose, menu: [{ action: "mail.attach" }], actions: [{ id: "new-document", label: "New Mail", run: props.another }, { id: "mail.attach", label: "Attach Files", run: attaching.show }] }, () =>
    vstack(
      { grow: 1 },
      form(),
      attaching.node(),
      dialog(
        { hidden: () => !asking(), gap: 14, padding: 20, w: 340, onCancel: () => setAsking(false) },
        label({ text: "Discard this message?", size: 17, weight: "bold" }),
        label({ text: "It hasn't been sent, and what you wrote isn't kept." }),
        hstack(
          { gap: 8, justify: "end" },
          button({ label: "Discard", onClick: close }),
          button({ label: "Keep writing", class: "primary", onClick: () => setAsking(false) }),
        ),
      ),
    ),
  );

  function form(): UiNode {
    const edit = (patch: Partial<Draft>) => setDraft((d) => ({ ...d, ...patch }));
    const [problem, setProblem] = signal("");
    const [sending, setSending] = signal(false);
    const send = () => {
      if (sending()) return;
      setSending(true);
      void props.send(draft()).then((wrong) => {
        setSending(false);
        if (wrong) setProblem(wrong);
        else close();
      });
    };
    // A new message starts in To; a reply in the text, above the quote.
    const to = textControl();
    const body = textControl();
    setTimeout(() => {
      if (props.draft.replyTo) {
        body.focus();
        body.select(0);
      } else to.focus();
    }, 0);

    // Text a field pastes itself; a picture or files come here, wherever the focus is.
    const paste = (e: PasteEvent) => {
      const added = pastedFiles(e, files());
      if (added.length > 0) edit({ attachments: [...files(), ...added] });
    };
    const unattach = (index: number) => edit({ attachments: files().filter((_, i) => i !== index) });
    const row = (text: string, field: UiNode) => hstack({ gap: 10, align: "center" }, label({ text, w: 60, color: "$muted" }), field);
    return vstack(
      { gap: 10, grow: 1, padding: 16, onPaste: paste },
      row("To", textField({ control: to, value: () => draft().to, onChange: (v) => edit({ to: v }), grow: 1 })),
      row("Cc", textField({ value: () => draft().cc, onChange: (v) => edit({ cc: v }), grow: 1 })),
      row("Subject", textField({ value: () => draft().subject, onChange: (v) => edit({ subject: v }), grow: 1 })),
      textArea({ control: body, value: () => draft().text, onChange: (v) => edit({ text: v }), grow: 1 }),
      each(
        () => files().map((f, index) => ({ ...f, index })),
        (f) => `${f.index} ${f.blob}`,
        (f) =>
          hstack(
            { gap: 6, align: "center", class: "attachment" },
            icon({ name: "paperclip", color: "$muted" }),
            label({ text: () => (f().size === undefined ? f().name : `${f().name}  ${sizeText(f().size!)}`), size: 12, grow: 1 }),
            button({ icon: "x", label: "Remove", class: "flat", onClick: () => unattach(f().index) }),
          ),
        { gap: 4 },
      ),
      label({ text: () => tooMuch(files()), class: "err", hidden: () => tooMuch(files()) === "" }),
      label({ text: problem, class: "err", hidden: () => problem() === "" || problem() === tooMuch(files()) }),
      hstack(
        { gap: 8, align: "center" },
        button({ icon: "paperclip", label: "Attach", onClick: attaching.show }),
        vstack({ grow: 1 }),
        button({ label: "Cancel", onClick: cancel }),
        button({ icon: "send", label: () => (sending() ? "Sending…" : "Send"), class: "primary", onClick: send }),
      ),
    );
  }
}
