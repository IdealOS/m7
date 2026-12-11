#!/bin/sh
# The Temporal spike's measurements, run on the device from the directory
# holding app-host.main, app-host.temporal, intl-bench (spikes/intl-bench's
# tool, reused) and bundles/ (see README.md).
set -eu
N=${N:-11}
for b in main temporal; do
	echo "### app-host.$b: $(wc -c <app-host.$b) bytes"
	echo "-- startup, exit at once (bundles/exit.js)"
	./intl-bench time ./app-host.$b bundles/exit.js "$N"
	echo "-- memory, never touches Temporal (bundles/idle.js)"
	./intl-bench mem ./app-host.$b bundles/idle.js 2000 7
done
echo "### app-host.temporal only"
echo "-- first touch: Temporal.Now.plainDateISO() (bundles/touch.js)"
./intl-bench time ./app-host.temporal bundles/touch.js "$N"
echo "-- memory and per-call cost, uses Temporal (bundles/work.js)"
./intl-bench mem ./app-host.temporal bundles/work.js 8000 5
