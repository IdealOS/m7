// canvas: A pannable, zoomable area with coordinates of its own, for drawings and slides.
import { canvas, label, rect, signal } from "@idealos/sdk";

export default () => {
  const [view, setView] = signal({ x: 0, y: 0, zoom: 1.5 });
  return canvas({ view, onView: setView, h: 160 },
    rect({ x: 20, y: 20, w: 100, h: 60, color: "#fde68a", radius: 6 }),
    label({ x: 30, y: 40, w: 80, h: 20, text: "Idea" }),
    rect({ x: 150, y: 50, w: 100, h: 60, color: "#a7f3d0", radius: 6 }),
    label({ x: 160, y: 70, w: 80, h: 20, text: "Plan" }));
};
