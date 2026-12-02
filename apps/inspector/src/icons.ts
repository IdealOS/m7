// Every icon name the compositor can draw. The list is the compositor's own
// (Lucide's names, bundled with its font), built into the Inspector so the
// picker offers exactly the names an edit will be accepted with.

import codepoints from "../../../crates/compositor/fonts/lucide-codepoints.json";

/** All icon names, in alphabetical order. */
export const ICON_NAMES: readonly string[] = Object.keys(codepoints).sort();
