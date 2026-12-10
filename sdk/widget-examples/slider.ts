// slider: A value chosen by dragging along a track.
import { hstack, label, signal, slider } from "@idealos/sdk";

export default () => {
  const [volume, setVolume] = signal(60);
  return hstack({ padding: 16, gap: 12, align: "center" },
    label({ text: "Volume" }),
    slider({ value: volume, min: 0, max: 100, step: 1, onChange: setVolume, grow: 1 }),
    label({ text: () => `${volume()}%`, w: 40, align: "right" }));
};
