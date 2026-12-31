import { PanelLeftClose, PanelLeftOpen, PanelRightClose, PanelRightOpen } from "lucide-react";
import { Button } from "react-aria-components";

interface Props {
  /** What the panel is called, in a sentence: "the lists". */
  name: string;
  /** The side of the window it's on. */
  side: "left" | "right";
  collapsed: boolean;
  onCollapse(on: boolean): void;
}

/** Collapses a side panel to a strip with this button in it, and brings it back. */
export function PanelToggle({ name, side, collapsed, onCollapse }: Props) {
  const [Close, Open] = side === "left" ? [PanelLeftClose, PanelLeftOpen] : [PanelRightClose, PanelRightOpen];
  const Icon = collapsed ? Open : Close;
  return (
    <Button
      className="icon-button panel-toggle"
      aria-label={`${collapsed ? "Show" : "Hide"} ${name}`}
      aria-expanded={!collapsed}
      onPress={() => onCollapse(!collapsed)}
    >
      <Icon size={16} aria-hidden />
    </Button>
  );
}
