#!/bin/sh
# The device half of tools/pi-weblite, which copies it over and runs it as
#   sh pi-weblite.sh URL
# Prints what tools/pi-metrics.ts reads: "KIB name N" lines and "S name N" lines.
# The numbers mean most right after a deploy, as tools/pi-nightly runs it: the
# compositor and weblited keep some of a page's memory, so a second run starts
# from a higher "before" and shows less growth.
# It keeps a bookmark for URL for as long as it runs and deletes it after, and
# closes Web Lite (open again after, at the test page, if it was open before).
# The page stays in the browsers' history.
set -u
URL="$1"
O=/opt/idealos/bin/osctl
APP=org.idealos.web-lite
doc=
opened=
was_open=
# shellcheck disable=SC2329 # run by the EXIT trap
clean_up() {
	[ -n "$opened" ] && $O app stop $APP >/dev/null 2>&1
	[ -n "$doc" ] && $O bus call db delete "{\"id\":\"$doc\"}" >/dev/null 2>&1
	[ -n "$was_open" ] && $O app launch $APP >/dev/null 2>&1
}
trap clean_up EXIT
trap 'exit 130' INT TERM HUP

# The resident set, in KiB, of the processes whose command line matches $1
# (an extended regular expression), together; 0 if there are none.
rss_of() {
	total=0
	for d in /proc/[0-9]*; do
		tr '\0' ' ' <"$d/cmdline" 2>/dev/null | grep -Eq "$1" || continue
		kib=$(awk '/^VmRSS:/ { print $2 }' "$d/status" 2>/dev/null)
		total=$((total + ${kib:-0}))
	done
	echo "$total"
}
app_rss() { rss_of "app-host .*--app $APP( |\$)"; }
# What Web Lite's window shows, as text.
window() { $O inspect tree --app $APP 2>/dev/null; }

echo "# Web Lite showing $URL"
if [ "$(app_rss)" -gt 0 ]; then
	was_open=1
	$O app stop $APP >/dev/null 2>&1
	sleep 3
fi
before=$(rss_of '(^|/)compositor( |$)')
weblited_before=$(rss_of '(^|/)weblited( |$)')

made=$($O bus call db create "{\"type\":\"Bookmark\",\"data\":{\"title\":\"Nightly memory test (safe to delete)\",\"url\":\"$URL\"}}" 2>&1)
doc=$(printf %s "$made" | sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p' | head -1)
[ -n "$doc" ] || { echo "pi-weblite: couldn't make the bookmark: $made"; exit 1; }
start=$(date +%s)
$O app open "$doc" >/dev/null || { echo "pi-weblite: couldn't open the bookmark in Web Lite"; exit 1; }
opened=1

# Shown once the window has a page and says neither "Loading" (the page or its
# pictures) nor that something went wrong: up to two minutes.
shown=
i=0
while [ $i -lt 120 ]; do
	sleep 1
	i=$((i + 1))
	text=$(window)
	printf %s "$text" | grep -q 'class.*err.*text="[^"]' && break
	if printf %s "$text" | grep -q 'html' && ! printf %s "$text" | grep -q 'Loading '; then
		shown=$(($(date +%s) - start))
		break
	fi
done
[ -n "$shown" ] || { echo "pi-weblite: the page didn't finish loading"; window | grep -i 'err\|Loading' | head -3; exit 1; }
# Its textures made and the worker's memory given back.
sleep 10

echo "S shown $shown"
echo "KIB app $(app_rss)"
echo "KIB weblited $(rss_of '(^|/)weblited( |$)')"
echo "KIB weblited_before $weblited_before"
echo "KIB worker $(rss_of '(^|/)weblite-worker( |$)')"
echo "KIB compositor $(rss_of '(^|/)compositor( |$)')"
echo "KIB compositor_before $before"

# Closed again: what isn't given back.
$O app stop $APP >/dev/null 2>&1
opened=
sleep 5
echo "KIB compositor_closed $(rss_of '(^|/)compositor( |$)')"
echo "KIB weblited_closed $(rss_of '(^|/)weblited( |$)')"
