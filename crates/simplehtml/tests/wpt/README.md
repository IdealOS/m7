# A web-platform-tests subset: CSS 2.1

Tests from [web-platform-tests](https://github.com/web-platform-tests/wpt)' `css/CSS2` that use only what simplehtml supports, one directory per area:

| area | from |
|---|---|
| `block` | `normal-flow`, `box-display`, `box` |
| `inline` | `linebox` |
| `margin-collapse` | `margin-padding-clear/margin-collapse-*` |
| `margin-padding` | the rest of `margin-padding-clear`, except `clear-*` |
| `lists` | `lists` |
| `tables` | `tables` |

`SOURCE` names the WPT commit they come from. `node tools/wpt-import.ts path/to/wpt` imports them. It leaves out a test that has scripts, images, forms or embedded documents, selectors other than types, classes, ids, `*`, descendants and children, `@` rules, or a property or `display` value simplehtml doesn't handle. It also adds an `id` (`wpt-N`) to each element in the body that hasn't one, so that every box is compared, and drops the `<![CDATA[` wrapper an XHTML test puts around its styles. Otherwise each page is as WPT has it. Beside each page, `NAME.json` is Chrome's layout of it, measured as for `tests/ahem/` (600 px wide, every font Ahem).

`tests/wpt.rs` lays out each page with `AhemMeasure` and compares the result with Chrome's, as `tests/ahem.rs` does. Each area's `expectations.txt` says which pages match. `scores.txt` counts, per area, how many of Chrome's boxes and line boxes ours match in size and how many in place. The test fails when a passing page stops matching, or when either count falls. Both the pass count and the scores can only go up. `UPDATE_WPT=1 cargo test -p simplehtml --test wpt` records gains and new pages. It never records a loss.

## License

The tests are web-platform-tests', under the 3-Clause BSD License in [LICENSE.md](LICENSE.md). Copyright © web-platform-tests contributors. The `id`s and the removed CDATA wrappers are the only changes.
