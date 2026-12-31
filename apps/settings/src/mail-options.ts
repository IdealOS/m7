// How the Mail app works, in the Mail section: Gmail's keyboard shortcuts, the app
// web links open in, and the senders whose pictures from the web always show. Mail (apps/mail/src/options.ts)
// reads the same settings, and adds a sender from an open message.

import { button, each, hstack, label, select, stored, toggle, vstack, type UiNode } from "moxonkit";
import { GMAIL_KEYS_KEY, LINK_APPS, linkAppFrom, LINKS_KEY, linkValue, PICTURE_SENDERS_KEY, sendersFrom } from "./mail.ts";

export function mailOptions(): UiNode {
  const links = stored(LINKS_KEY, linkAppFrom);
  const gmailKeys = stored(GMAIL_KEYS_KEY, (v) => v === true);
  const senders = stored(PICTURE_SENDERS_KEY, sendersFrom);
  const muted = (text: string) => label({ text, size: 12, color: "$muted" });
  return vstack(
    { gap: 10 },
    toggle({ label: "Gmail keyboard shortcuts", checked: gmailKeys.value, onChange: gmailKeys.save }),
    muted("Press e to archive, r to reply, j and k to move between conversations. Press ? in Mail for them all."),
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Open web links in" }),
      select({ options: LINK_APPS, value: links.value, onChange: (v) => links.save(linkValue(v)) }),
    ),
    muted("Web Lite is quicker and takes less memory, but some pages need Web."),
    vstack(
      { gap: 6 },
      label({ text: "Always show pictures from", weight: "bold" }),
      muted("Pictures from the web show without asking in mail from these senders, who can then tell when you open it. Add one with “Always from this sender” above a message in Mail."),
      label({ text: "No senders yet.", color: "$muted", hidden: () => senders.value().length > 0 }),
      each(
        senders.value,
        (s) => s,
        (s) =>
          hstack(
            { gap: 8, align: "center" },
            label({ text: s, truncate: true, w: 300 }),
            button({ label: "Remove", class: "flat", onClick: () => senders.save(senders.value().filter((o) => o !== s())) }),
          ),
        { gap: 2 },
      ),
    ),
  );
}
