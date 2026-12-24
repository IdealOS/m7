// The sidebar: USB drives plugged in, then the computers on the network, each
// with the shares it offers the account logged in to it listed under it (see
// `sidebarRows`). Headings and notes ("Listing shares…") can't be chosen.

import { button, hstack, icon, label, vstack, virtualList, type UiNode } from "@idealos/sdk";
import { driveName, type Place } from "./places.ts";

/** A sidebar row's height, in logical pixels. */
const ROW = 28;
/** How far a share is indented under its computer. */
const INDENT = 22;

const RESCAN = "Rescan shares";
const LOG_OUT = "Log out of ";

export interface SidebarProps {
  rows: () => Place[];
  /** The chosen row's key. */
  chosen: () => string | undefined;
  choose: (place: Place) => void;
  /** Look for computers and list their shares again (from the context menu). */
  rescan: () => void;
  /** Log out of the computer a row is on (from its context menu). */
  logOut: (place: Place) => void;
  /** Ask for a computer by its address. */
  connect: () => void;
}

function iconOf(p: Place): string {
  switch (p.kind) {
    case "drive":
      return "usb";
    case "computer":
      return "monitor";
    case "share":
      return "folder";
    default:
      return "";
  }
}

function textOf(p: Place): string {
  switch (p.kind) {
    case "heading":
    case "note":
      return p.text;
    case "drive":
      return driveName(p.drive);
    case "computer":
      return p.computer.name;
    case "share":
      return p.share.name;
  }
}

export function sidebar(props: SidebarProps): UiNode {
  const row = (i: number) => props.rows()[i];
  const chosenIndex = () => {
    const k = props.chosen();
    const i = props.rows().findIndex((r) => r.key === k);
    return i >= 0 ? [i] : [];
  };
  const chosenPlace = () => props.rows().find((r) => r.key === props.chosen());
  const loggedIn = (p: Place | undefined) => p?.kind === "share" || (p?.kind === "computer" && p.login !== undefined);

  const render = (i: number) => {
    const p = () => row(i);
    const isHeading = () => p()?.kind === "heading";
    const isNote = () => p()?.kind === "note";
    return hstack(
      {
        gap: 8,
        align: "center",
        padding: () => [isHeading() ? 8 : 0, 10, 0, p()?.kind === "share" || isNote() ? 10 + INDENT : 10],
        hidden: () => p() === undefined,
      },
      icon({ name: () => (p() ? iconOf(p()!) : ""), color: "$muted", hidden: () => isHeading() || isNote() }),
      label({
        text: () => (p() ? textOf(p()!) : ""),
        truncate: true,
        grow: 1,
        size: () => (isHeading() || isNote() ? 12 : 14),
        color: () => (isHeading() || isNote() ? "$muted" : "$text"),
        weight: () => (isHeading() ? "bold" : "normal"),
      }),
      // A computer you're logged in to says so.
      icon({ name: "lock-open", size: 12, color: "$muted", hidden: () => !(p()?.kind === "computer" && loggedIn(p())) }),
    );
  };

  return vstack(
    { grow: 1, gap: 8, padding: [8, 0] },
    virtualList(
      {
        count: () => props.rows().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: chosenIndex,
        onSelectionChange: (sel) => {
          const p = props.rows()[sel[0] ?? -1];
          if (p && p.kind !== "heading" && p.kind !== "note" && p.key !== props.chosen()) props.choose(p);
        },
        contextMenu: () => {
          const p = chosenPlace();
          const out = loggedIn(p) && p && (p.kind === "computer" || p.kind === "share") ? [LOG_OUT + p.computer.name] : [];
          return [RESCAN, ...out];
        },
        onContextMenu: (item) => {
          if (item === RESCAN) return props.rescan();
          // The computer it names: the click may have chosen another row since.
          const p = props.rows().find((r) => r.kind === "computer" && LOG_OUT + r.computer.name === item);
          if (p) props.logOut(p);
        },
      },
      render,
    ),
    hstack({ padding: [0, 10] }, button({ icon: "plus", label: "Connect to server…", onClick: props.connect, grow: 1 })),
  );
}
