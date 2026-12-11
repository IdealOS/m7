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
echo "-- memory, uses Temporal (bundles/work.js)"
./intl-bench mem ./app-host.temporal bundles/work.js 8000 5
echo "-- per-call cost: medians of 5 runs of bundles/work.js (exiting at once)"
sed 's/^setTimeout.*/__idealos.exit(0);/' bundles/work.js >bundles/work-once.js
for i in 1 2 3 4 5; do ./intl-bench time ./app-host.temporal bundles/work-once.js 1; done 2>&1 |
	grep '^  ' | sed 's/^ *//' |
	awk -F': ' '{ v[$1] = v[$1] " " $2+0; u[$1] = $2; sub(/^[0-9.]+ */, "", u[$1]) }
		END { for (k in v) { n = split(v[k], a, " "); for (i = 1; i <= n; i++) for (j = i + 1; j <= n; j++) if (a[j] < a[i]) { t = a[i]; a[i] = a[j]; a[j] = t }
			printf "  %s: median %s %s (n=%d)\n", k, a[int((n + 1) / 2)], u[k], n } }' | sort
