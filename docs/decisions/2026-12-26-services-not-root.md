# Services stop running as root, on the development image too

2026-12-26, Josh. Issue [#1437](https://github.com/moxonhq/moxon-os/issues/1437). Decided; the work has not started.

**Decision.** Services run as their own users with only the access each needs, and
that holds on the development image as well as a release one.

**Why.** Everything runs as root today, so the bus's permission checks are the only
wall, and a fault in any service that reads untrusted data has the whole device.
If the development image stayed root, the image everyone actually runs would never
exercise the real arrangement, and it would break unnoticed.

**What follows.**

- Development tools that rely on root (deploying one binary, reading any file over
  SSH) need a deliberate way through, not a root service.
- Each service's needs (files, devices, network) get written down, which is also what
  a shared service base ([#1435](https://github.com/moxonhq/moxon-os/issues/1435)) wants.
