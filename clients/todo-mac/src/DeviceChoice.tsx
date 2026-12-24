import { Label, Radio, RadioGroup } from "react-aria-components";
import type { Device } from "./backend.ts";

interface Props {
  /** The one chosen. */
  device?: Device | null;
  /** Those on the network. */
  found: Device[];
  onChoose(device: Device): void;
}

/** Those on the network, and the one chosen though it isn't. */
export function DeviceChoice({ device, found, onChoose }: Props) {
  const missing = device && !found.some((d) => d.key === device.key) ? device : null;
  if (found.length === 0 && !missing) return null;
  const option = (d: Device, note = "") => (
    <Radio key={d.key} value={d.key} isDisabled={d === missing}>
      {d.name}
      {note && <span className="muted">{note}</span>}
    </Radio>
  );
  const choose = (key: string) => {
    const chosen = found.find((d) => d.key === key);
    if (chosen) onChoose(chosen);
  };
  return (
    <RadioGroup className="choices" value={device?.key ?? null} onChange={choose}>
      <Label>Device</Label>
      <div className="options">
        {missing && option(missing, "not found")}
        {found.map((d) => option(d, missing?.name === d.name ? "has a different key" : ""))}
      </div>
    </RadioGroup>
  );
}
