# The baseline hardware is the 2 GB Pi 4 with a 16 GB card

2026-12-26, Josh.

**Decision.** IdealOS has to work on a Raspberry Pi 4 with 2 GB of memory and a 16 GB
SD card. Bigger boards are welcome and are not the measure.

**Why.** It is the board on the desk, and a small fixed target keeps the system honest
about memory and disk. The README used to say 8 GB, which no test ever ran on.

**What follows.**

- Memory and disk are things to manage, not assume: the kill order, the low-disk
  notice and the import check ([#1431](https://github.com/moxonhq/moxon-os/issues/1431)) exist because of this.
- Measurements that count are the ones from this board (the nightly, `tools/pi-latency`).
- A feature that needs more than the baseline has to say so and degrade without it.
