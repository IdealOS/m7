// Sending a value that changes faster than it can be sent: a slider's while it's
// dragged. One send is in flight at a time; values that come meanwhile replace
// each other, and the last one goes when the send in flight is answered. So a
// drag costs a few round trips, not one per pointer movement, and it still ends
// on the value it ended at.

export function latestOnly<T>(send: (value: T) => Promise<unknown>): (value: T) => void {
  let busy = false;
  let waiting: { value: T } | null = null;
  const go = (value: T) => {
    busy = true;
    const next = () => {
      busy = false;
      if (waiting) {
        const w = waiting;
        waiting = null;
        go(w.value);
      }
    };
    send(value).then(next, next);
  };
  return (value: T) => {
    if (busy) waiting = { value };
    else go(value);
  };
}
