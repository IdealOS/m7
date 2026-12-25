// The SDK types that what's shared with the device's apps uses: the Todo rules
// (apps/todo/src/todo.ts) and the Editor's names for formats (apps/editor/src/library.ts).

/** A database document, as the app's `docs` command returns it (protocol::db::Doc). */
export type Doc = {
  /** A UUIDv7, so ids sort by creation time. */
  id: string;
  type: string;
  /** When it was created and last changed, in ms since the Unix epoch. */
  created: number;
  updated: number;
  data: Record<string, unknown>;
};

/** What the Editor styles as it's typed (sdk/src/ui.ts). */
export type Syntax =
  "markdown" | "rust" | "javascript" | "typescript" | "python" | "json" | "shell" | "css" | "c" | "go";
