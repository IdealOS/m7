import type { ReactNode } from "react";
import { Link } from "react-aria-components";

interface Props {
  to: string;
  onOpen(url: string): void;
  children: ReactNode;
}

/** A link to a web or email address. It isn't the page's own, which would take the app's
 * window there. Where it goes is its tooltip. */
export function WebLink({ to, onOpen, children }: Props) {
  return (
    <span title={to}>
      <Link onPress={() => onOpen(to)}>{children}</Link>
    </span>
  );
}
