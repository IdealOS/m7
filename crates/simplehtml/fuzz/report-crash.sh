#!/bin/sh
# Files a GitHub issue for what fuzzing TARGET left in artifacts/TARGET/ (a
# crash, timeout or out-of-memory input), for the nightly run: the input
# minimized, the panic, the input as a page or tree (as regress.sh keeps it)
# and its exact bytes. An open `fuzzing` issue with the same message, numbers
# aside, gets no second one. Needs gh, signed in (GH_TOKEN) with issues:write.
# With DRY_RUN=1 it prints the issue instead.
#
#     ./report-crash.sh email https://github.com/…/actions/runs/123
set -eu
[ $# -eq 2 ] || { echo "usage: $0 TARGET RUN_URL" >&2; exit 2; }
target=$1 run_url=$2
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
found=$(find "artifacts/$target" -type f \( -name 'crash-*' -o -name 'timeout-*' -o -name 'oom-*' \) 2>/dev/null | head -1)
[ -n "$found" ] || { echo "nothing to report for $target"; exit 0; }
input=$found
case $(basename "$found") in
    crash-*)
        cargo +nightly fuzz tmin "$target" "$found" -- -runs=20000 > /dev/null 2>&1 || true
        # tmin writes each smaller input as it finds it: the newest is the smallest.
        # shellcheck disable=SC2012
        smallest=$(ls -t "artifacts/$target"/minimized-from-* 2>/dev/null | head -1)
        [ -n "$smallest" ] && input=$smallest
        ;;
esac
replay=$(cargo +nightly fuzz run "$target" "$input" -- -timeout=10 2>&1 || true)
message=$(printf '%s\n' "$replay" | grep -A1 "panicked at" | tail -1)
[ -n "$message" ] || message="$(basename "$found" | cut -d- -f1) ($(printf '%s\n' "$replay" | grep -m1 -o 'ERROR: libFuzzer: [a-z-]*' || echo 'no panic'))"
title=$(printf 'Fuzzing (%s): %s' "$target" "$message" | cut -c1-120)
key() { tr -d '\n' | sed 's/-*[0-9][0-9.]*/N/g'; }
mine=$(printf '%s' "$title" | key)
if gh issue list --label fuzzing --state open --limit 200 --json title -q '.[].title' | while read -r open; do
    if [ "$(printf '%s' "$open" | key)" = "$mine" ]; then echo same; fi
done | grep -q same; then
    echo "already open: $title"
    exit 0
fi
saved=$(mktemp)
FUZZ_SAVE=$saved cargo +nightly fuzz run "$target" "$input" > /dev/null 2>&1 || true
case $target in layout_doc) lang=json kind="tree (tests/regressions/NAME.tree.json)" ;; *) lang=html kind="page (tests/regressions/NAME.html)" ;; esac
bytes=$(base64 < "$input" | tr -d '\n')
body=$(mktemp)
{
    echo "The nightly fuzz run ($run_url) found an input that breaks \`$target\`:"
    echo
    echo '```'
    printf '%s\n' "$message"
    echo '```'
    echo
    if [ "$(wc -c < "$saved")" -lt 30000 ]; then
        echo "<details><summary>The input as a $kind</summary>"
        echo
        echo "\`\`\`$lang"
        cat "$saved"
        echo '```'
        echo "</details>"
        echo
    fi
    echo "To repeat it, in \`crates/simplehtml/fuzz\`:"
    echo
    echo '```sh'
    if [ "${#bytes}" -lt 30000 ]; then
        echo "echo '$bytes' | base64 -d > input"
    else
        echo "# The input is too long for an issue: it's in the run's fuzz-$target artifact."
    fi
    echo "cargo +nightly fuzz run $target input"
    echo "./regress.sh $target input NAME   # keep it as a regression test, then fix it"
    echo '```'
} > "$body"
if [ "${DRY_RUN:-}" = 1 ]; then
    printf 'title: %s\n\n' "$title"
    cat "$body"
    exit 0
fi
gh label create fuzzing --color B60205 --description "Found by fuzzing simplehtml" 2> /dev/null || true
gh issue create --title "$title" --label fuzzing --body-file "$body"
