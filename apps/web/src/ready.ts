// Holding addresses back until the page can take them. Servo drops a load sent
// before the page's first one has started ("LoadUrl for unknown browsing
// context"), so an address another app opened while Web wasn't running would
// be lost and Web would show its start page (#664). Addresses go to the page
// once it says anything (its address or a load state), or after `fallbackMs`
// in case it never does.

export interface Gate {
  /** The page said something: it can take addresses now. */
  ready(): void;
  /** Send `url` now if the page can take it, or once it can. */
  send(url: string): void;
}

export function gate(navigate: (url: string) => void, fallbackMs: number, timer = setTimeout): Gate {
  let open = false;
  let waiting: string | null = null;
  const ready = () => {
    if (open) return;
    open = true;
    if (waiting !== null) {
      const url = waiting;
      waiting = null;
      navigate(url);
    }
  };
  timer(ready, fallbackMs);
  return {
    ready,
    // Only the last address opened meanwhile matters: the page shows one.
    send: (url) => (open ? navigate(url) : void (waiting = url)),
  };
}
