#!/bin/sh
# The Intl spike's measurements, run on the device from the directory holding
# app-host.main, app-host.intl, intl-bench and bundles/ (see README.md).
set -eu
N=${N:-11}
for b in main intl; do
	echo "### app-host.$b: $(wc -c <app-host.$b) bytes"
	echo "-- startup, exit at once (bundles/exit.js)"
	./intl-bench time ./app-host.$b bundles/exit.js "$N"
	echo "-- memory, never touches Intl (bundles/idle.js)"
	./intl-bench mem ./app-host.$b bundles/idle.js 2000 7
done
echo "### app-host.intl only"
echo "-- first touch: one DateTimeFormat (bundles/touch.js)"
./intl-bench time ./app-host.intl bundles/touch.js "$N"
echo "-- memory and per-call cost, uses Intl (bundles/work.js)"
./intl-bench mem ./app-host.intl bundles/work.js 8000 5
echo "-- time zone, TZ=Europe/Paris (bundles/tz.js)"
TZ=Europe/Paris ./intl-bench time ./app-host.intl bundles/tz.js 1
if [ -d /usr/share/zoneinfo ]; then echo "(the device has /usr/share/zoneinfo)"; else echo "(no /usr/share/zoneinfo on this device)"; fi
