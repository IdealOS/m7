// Shapes as nodes on a canvas.

import { untrack } from "./signals.ts";
import { svg } from "./svg.ts";
import { group, type GroupProps, image, label, layers, path, vstack, type ObjectChange, type UiNode } from "./ui.ts";
import { dashes, heads, INSET, outline, TEXT_SIZE, type Shape } from "./shapes.ts";

/** What the canvas just did to a shape, shown as it says until it's worked in. */
export type Raw = (id: string) => Omit<ObjectChange, "object"> | undefined;

const INK = "#1e1e1e";

/** One shape. With `raw`, it's an object the user can edit. `more` is for its group, and
 * `over` goes in it, on top. */
export function shapeNode(s: () => Shape, raw?: Raw, more: GroupProps = {}, ...over: UiNode[]): UiNode {
  const { id, kind } = untrack(s);
  const now = () => raw?.(id);
  return group(
    {
      ...more,
      ...(raw ? { object: id } : {}),
      x: () => now()?.x ?? s().x,
      y: () => now()?.y ?? s().y,
      w: () => s().w,
      h: () => s().h,
      rotate: () => now()?.rotate ?? s().rotate ?? 0,
      scale_x: () => now()?.scale_x ?? 1,
      scale_y: () => now()?.scale_y ?? 1,
      opacity: () => s().opacity ?? 1,
    },
    ...inside(s, kind, now),
    ...over,
  );
}

function inside(s: () => Shape, kind: Shape["kind"], now: () => { d?: string } | undefined): UiNode[] {
  const scale = { x: () => s().w / (s().w0 ?? s().w), y: () => s().h / (s().h0 ?? s().h) };
  switch (kind) {
    case "text":
      return [
        label({
          x: 0, y: 0, class: "words", w: () => s().w, h: () => s().h, text: () => s().text || " ", size: () => s().textSize ?? TEXT_SIZE,
          color: () => s().textColor ?? INK, weight: () => (s().bold ? "bold" : "normal"), align: () => s().align ?? "left",
        }),
      ];
    case "image":
      return [image({ x: 0, y: 0, w: () => s().w, h: () => s().h, blob: () => s().blob?.$blob ?? "" })];
    case "group":
      return [
        layers(
          () => [...(s().parts ?? [])],
          (p) => p.id,
          (p) => shapeNode(p),
          { x: 0, y: 0, w: () => s().w0 ?? s().w, h: () => s().h0 ?? s().h, scale_x: scale.x, scale_y: scale.y, origin_x: 0, origin_y: 0 },
        ),
      ];
    case "art": {
      const { node, w0 = 1, h0 = 1 } = untrack(s);
      const drawing = { width: w0, height: h0, nodes: node ? [node] : [] };
      return [group({ x: 0, y: 0, w: w0, h: h0, scale_x: scale.x, scale_y: scale.y, origin_x: 0, origin_y: 0 }, svg(drawing))];
    }
    default: {
      const width = () => s().strokeWidth ?? 1;
      const stroke = () => s().stroke ?? "none";
      return [
        path({
          x: 0, y: 0, d: () => now()?.d ?? outline(s()), fill: () => s().fill ?? "none", fill_rule: () => s().rule ?? "nonzero",
          stroke, stroke_width: width, stroke_dash: () => dashes(s().dash, width()),
          stroke_cap: () => (s().dash === "dotted" ? "round" : (s().cap ?? "butt")), stroke_join: () => s().join ?? "miter",
        }),
        path({ x: 0, y: 0, d: () => heads(s()) || "M0 0", fill: "none", stroke, stroke_width: width, stroke_cap: "round", stroke_join: "round", hidden: () => heads(s()) === "" }),
        vstack(
          { x: 0, y: 0, w: () => s().w, h: () => s().h, justify: "center", align: "stretch", padding: [0, INSET], hidden: () => !s().text },
          label({
            class: "words", text: () => s().text ?? "", size: () => s().textSize ?? TEXT_SIZE, color: () => s().textColor ?? INK,
            weight: () => (s().bold ? "bold" : "normal"), align: () => s().align ?? "center",
          }),
        ),
      ];
    }
  }
}
