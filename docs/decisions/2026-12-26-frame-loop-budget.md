# The compositor serves requests within a time budget, by turns

2026-12-26. Issue [#1430](https://github.com/moxonhq/moxon-os/issues/1430); pull requests 1446 and 1447.

**Decision.** The compositor's frame loop spends at most 4 ms a pass on requests from
the bus (`CALL_BUDGET`). Senders take turns, eight requests at a time, so one busy app
cannot hold the others up. A sender with more than 256 requests waiting has further
ones refused with the error `busy`. The SDK sends a window's commits one at a time:
the next goes when the last is answered.

**Why.** Requests used to be drained to the end before a frame was drawn. One app
sending commits faster than they could be served froze the pointer for the whole
desktop: 18 to 66 s late on the Pi. A desktop must stay responsive whatever one app does.

**What follows.**

- A request to the compositor can now fail with `busy`. Callers that send without
  waiting must expect it; apps on the SDK never see it.
- Work added to the frame loop has to fit the budget or move off the loop
  ([#1438](https://github.com/moxonhq/moxon-os/issues/1438), [#1440](https://github.com/moxonhq/moxon-os/issues/1440)).
- The nightly's stress part holds this in place ([#1432](https://github.com/moxonhq/moxon-os/issues/1432)): the
  pointer at most 250 ms late under a flood.
