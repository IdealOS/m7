// A badly behaved app, for the stress test in tools/pi-latency: it sends the
// compositor commits as fast as it can and waits for none of them. It goes around
// the SDK's windows, which send one commit at a time, to be what the compositor's
// own limits have to stand up to (#1430). It is never installed: the test runs it
// with `app-host --source` and stops it. Kept out of fixtures/apps, which are.
import { label, openWindow, request, vstack, type UiNode } from "@idealos/sdk";

let shown: UiNode | undefined;
const win = await openWindow({ title: "Flood", width: 300, height: 120 }, () => vstack({ padding: 8 }, (shown = label({ text: "0" }))));
const id = shown!.id;
let sent = 0;
let refused = 0;
let last = Date.now();

function tick() {
  for (let i = 0; i < 20; i++) {
    sent++;
    const ops = [{ op: "set", id, props: { text: String(sent) } }];
    request("compositor", "commit", { window: win.id, ops }).catch(() => refused++);
  }
  const now = Date.now();
  if (now - last >= 2000) {
    console.error(`flood: ${Math.round((sent * 1000) / (now - last))} commits/s, ${refused} refused`);
    sent = 0;
    refused = 0;
    last = now;
  }
  setTimeout(tick, 0);
}
tick();
await new Promise(() => {});
