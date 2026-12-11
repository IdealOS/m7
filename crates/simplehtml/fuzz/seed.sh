#!/bin/sh
# Seeds the fuzz targets' corpora from the test corpus, so fuzzing starts from
# real email rather than from nothing: whole pages for `normalize`, their
# style sheets for `css`. `layout_doc` and `email` read bytes as choices, not
# text, so they start empty and grow their own. Run from anywhere.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
pages="$here/../tests/corpus"
mkdir -p "$here/corpus/normalize" "$here/corpus/css" "$here/corpus/layout_doc" "$here/corpus/email"
find "$pages" -name '*.html' | while read -r page; do
    name=$(basename "$(dirname "$page")")-$(basename "$page" .html)
    cp "$page" "$here/corpus/normalize/$name"
    # Everything between <style> tags, without the tags.
    sed -n '/<style[^>]*>/,/<\/style>/p' "$page" | sed 's/<\/*style[^>]*>//g' > "$here/corpus/css/$name"
    [ -s "$here/corpus/css/$name" ] || rm "$here/corpus/css/$name"
done
echo "seeded: $(find "$here/corpus/normalize" -type f | wc -l) pages, $(find "$here/corpus/css" -type f | wc -l) sheets"
