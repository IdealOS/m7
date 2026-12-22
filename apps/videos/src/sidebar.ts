// The sidebar: the videos on this device, then the Jellyfin server's
// libraries (with Continue watching and Next up first, when there's something in them), or a
// row to sign in. Headings can't be chosen.

import { hstack, icon, label, virtualList, type UiNode } from "@idealos/sdk";
import { placeKey, type Place, type Row } from "./jellyfin.ts";

export type { Place, Row };

const ROW = 30;

export function sidebar(props: { rows: () => Row[]; chosen: () => Place; choose: (p: Place) => void }): UiNode {
  const row = (i: number) => props.rows()[i];
  const chosenIndex = () => {
    const k = placeKey(props.chosen());
    const i = props.rows().findIndex((r) => "place" in r && placeKey(r.place) === k);
    return i >= 0 ? [i] : [];
  };
  return virtualList(
    {
      count: () => props.rows().length,
      rowHeight: ROW,
      grow: 1,
      selectable: "single",
      selected: chosenIndex,
      onSelectionChange: (sel) => {
        const r = row(sel[0] ?? -1);
        if (r && "place" in r && placeKey(r.place) !== placeKey(props.chosen())) props.choose(r.place);
      },
    },
    (i) => {
      const r = () => row(i);
      const isHeading = () => r() !== undefined && "heading" in r()!;
      return hstack(
        { gap: 8, align: "center", padding: () => [isHeading() ? 10 : 0, 12, 0, 12], hidden: () => r() === undefined },
        icon({ name: () => (r() && "icon" in r()! ? (r() as { icon: string }).icon : ""), color: "$muted", hidden: isHeading }),
        label({
          text: () => {
            const x = r();
            return x ? ("heading" in x ? x.heading : x.text) : "";
          },
          truncate: true,
          grow: 1,
          size: () => (isHeading() ? 12 : 14),
          color: () => (isHeading() ? "$muted" : "$text"),
          weight: () => (isHeading() ? "bold" : "normal"),
        }),
      );
    },
  );
}
