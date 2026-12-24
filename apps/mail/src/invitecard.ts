/// <reference path="../../../sdk/src/temporal.d.ts" />
// The card a meeting invite shows at the top of its message: what, when,
// where and who's asking, and Accept, Maybe and Decline, which answer through
// the synced Event so Google tells the organizer (see invite.ts).

import { buttonGroup, db, each, hstack, icon, label, memo, onCleanup, signal, vstack, type UiNode } from "@idealos/sdk";
import {
  answerable,
  answerableUnsynced,
  eventFor,
  inviteEventOf,
  inviteStatusText,
  inviteWhenText,
  replyEvent,
  replyPatch,
  type Invite,
  type Response,
} from "./invite.ts";

const ANSWERS: { response: Response; label: string; icon: "check" | "circle-help" | "x" }[] = [
  { response: "accepted", label: "Accept", icon: "check" },
  { response: "tentative", label: "Maybe", icon: "circle-help" },
  { response: "declined", label: "Decline", icon: "x" },
];

/** The invite card for the message whose invite `invite` gives, if it has one. */
export function inviteCard(invite: () => Invite | null): UiNode {
  // One card for each invite shown, so its Events' query follows it.
  return each(
    () => {
      const i = invite();
      return i ? [i] : [];
    },
    (i) => `${i.method} ${i.uid} ${i.recurrenceId}`,
    (i) => card(i),
    { grow: 0 },
  );
}

function card(invite: () => Invite): UiNode {
  const tz = Temporal.Now.timeZoneId();
  const uid = invite().uid;
  const eventDocs = db.live({
    type: "Event",
    where: { uid },
    fields: ["startMs", "attendees", "reply", "pending", "syncError", "recurringEventId", "eventId"],
    limit: 500,
  });
  onCleanup(() => eventDocs.close());
  const event = memo(() => eventFor(invite(), eventDocs().map(inviteEventOf), tz, Date.now()));
  const [failure, setFailure] = signal("");
  const answer = (response: Response) => {
    const e = event();
    setFailure("");
    const made = e ? null : replyEvent(invite(), tz, response);
    if (!e && !made) return;
    const sent = e ? db.update(e.id, replyPatch(invite(), e, response)) : db.put("Event", made!);
    sent.catch((err: Error) => setFailure(`Couldn't answer: ${err.message}`));
  };
  const when = () => inviteWhenText(invite(), tz);
  const organizer = () => {
    const o = invite().organizer;
    return o ? `From ${o.name ? `${o.name} <${o.address}>` : o.address}` : "";
  };
  const status = () => failure() || inviteStatusText(invite(), event(), tz, Date.now());
  const canAnswer = () => (event() ? answerable(invite()) : answerableUnsynced(invite(), tz, Date.now()));
  const cancelled = () => invite().method === "CANCEL" || invite().status === "CANCELLED";
  return vstack(
    { gap: 6, padding: [10, 12], class: "invite" },
    hstack(
      { gap: 8, align: "center" },
      icon({ name: () => (cancelled() ? "calendar-x" : invite().method === "REPLY" ? "calendar-check" : "calendar"), color: "$accent" }),
      label({ text: () => invite().title || "(No title)", weight: "bold", grow: 1, truncate: true }),
      icon({ name: "repeat", size: 14, color: "$muted", hidden: () => !invite().repeats }),
    ),
    label({ text: when, hidden: () => when() === "" }),
    hstack(
      { gap: 6, align: "center", hidden: () => invite().location === "" },
      icon({ name: "map-pin", size: 14, color: "$muted" }),
      label({ text: () => invite().location, size: 12, color: "$muted", grow: 1, truncate: true }),
    ),
    label({ text: organizer, size: 12, color: "$muted", truncate: true, hidden: () => organizer() === "" }),
    hstack(
      { gap: 10, align: "center", wrap: true },
      buttonGroup(
        { hidden: () => !canAnswer() },
        ...ANSWERS.map((a) => ({
          label: a.label,
          icon: a.icon,
          class: () => (event()?.response === a.response ? "primary" : ""),
          onClick: () => answer(a.response),
        })),
      ),
      label({ text: status, size: 12, color: "$muted", class: () => (failure() || event()?.syncError ? "err" : ""), grow: 1 }),
    ),
  );
}
