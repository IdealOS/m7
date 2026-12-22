// The guest's window (guest/src/lib.rs) in JavaScript, on the raw bus API.
let windowId;
let clicks = 0;
const commit = (ops) => __idealos.request("compositor", "commit", { window: windowId, ops });
const cancel = __idealos.stream("compositor", "open_window", { title: "Spike", width: 260, height: 130 }, (ev) => {
  if (ev.kind === "opened") {
    windowId = ev.window;
    commit([
      { op: "create", id: 2, type: "vstack", props: { padding: 18, gap: 14 } },
      { op: "create", id: 3, type: "label", props: { text: "Count: 0", size: 22, weight: "bold" } },
      { op: "create", id: 4, type: "button", props: { label: "Add one" } },
      { op: "insert", parent: 1, child: 2, index: 0 },
      { op: "insert", parent: 2, child: 3, index: 0 },
      { op: "insert", parent: 2, child: 4, index: 1 },
      { op: "listen", id: 4, events: ["click"] },
    ]).then(() => console.log(`READY ${Date.now()}`));
  } else if (ev.kind === "event" && ev.node === 4) {
    clicks += 1;
    commit([{ op: "set", id: 3, props: { text: `Count: ${clicks}` } }]);
  } else if (ev.kind === "close") {
    cancel();
  }
}, (err) => err && console.error(err.message));
