// The one SDK type the IdealOS Todo rules (apps/todo/src/todo.ts) use: a database
// document, as the app's `docs` command returns it (protocol::db::Doc).
export type Doc = {
  /** A UUIDv7, so ids sort by creation time. */
  id: string;
  type: string;
  /** When it was created and last changed, in ms since the Unix epoch. */
  created: number;
  updated: number;
  data: Record<string, unknown>;
};
