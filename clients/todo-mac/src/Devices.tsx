import type { ReactNode } from "react";
import { Button, Label, Radio, RadioGroup, Switch } from "react-aria-components";
import type { ControlStatus, Device, Edge } from "./backend.ts";
import { EDGES, controlLine } from "./control.ts";
import type { ControlState } from "./control.ts";

interface Props {
  control: ControlState;
  status: ControlStatus;
  /** Opens the form for joining the vault. */
  onJoin(): void;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** The devices near this Mac, and sharing its mouse and keyboard with one. */
export function Devices({ control, status, onJoin, children }: Props) {
  const { on, edge, stage, why } = status;
  const line = controlLine(status);
  return (
    <main className="main">
      <header className="main-header">
        <h1>Devices</h1>
      </header>
      <div className="devices">
        <h2>Mouse and keyboard</h2>
        <p className="muted">
          Use this Mac's mouse and keyboard on a device running IdealOS. Push the pointer past the edge of the screen
          and it goes to the device, and so does what you type.
        </p>
        <Switch className="switch" isSelected={on} onChange={(on) => void control.set({ on })}>
          <span className="track" aria-hidden />
          Share this Mac's mouse and keyboard
        </Switch>
        {control.error && (
          <p className="error" role="alert">
            {control.error}
          </p>
        )}
        {on && (
          <>
            <div className="control-state" role="status">
              <strong>{line.title}</strong>
              {line.text && <p>{line.text}</p>}
              {why && <p className="muted">{why}</p>}
              {stage === "permission" && (
                <Button className="primary-button" onPress={() => void control.ask()}>
                  Open System Settings…
                </Button>
              )}
              {stage === "join" && (
                <Button className="primary-button" onPress={onJoin}>
                  Join your vault…
                </Button>
              )}
            </div>
            <DeviceChoice status={status} onChoose={(device) => void control.set({ device })} />
            <RadioGroup
              className="choices across"
              value={edge}
              onChange={(edge) => void control.set({ edge: edge as Edge })}
            >
              <Label>Edge of this Mac's screen that leads there</Label>
              <div className="options">
                {EDGES.map(({ edge, name }) => (
                  <Radio key={edge} value={edge}>
                    {name}
                  </Radio>
                ))}
              </div>
            </RadioGroup>
            <p className="muted">
              Control-Option-Command-Escape brings the pointer back from anywhere. Command, Option and Control are the
              same keys there. Volume and brightness keys stay with this Mac.
            </p>
          </>
        )}
      </div>
      {children}
    </main>
  );
}

interface ChoiceProps {
  status: ControlStatus;
  onChoose(key: string): void;
}

/** Those on the network, and the one chosen though it isn't. */
function DeviceChoice({ status: { device, found }, onChoose }: ChoiceProps) {
  const missing = device && !found.some((d) => d.key === device.key) ? device : null;
  if (found.length === 0 && !missing) return null;
  const option = (d: Device, note = "") => (
    <Radio key={d.key} value={d.key} isDisabled={d === missing}>
      {d.name}
      {note && <span className="muted">{note}</span>}
    </Radio>
  );
  return (
    <RadioGroup className="choices" value={device?.key ?? null} onChange={onChoose}>
      <Label>Device</Label>
      <div className="options">
        {missing && option(missing, "not found")}
        {found.map((d) => option(d, missing?.name === d.name ? "has a different key" : ""))}
      </div>
    </RadioGroup>
  );
}
