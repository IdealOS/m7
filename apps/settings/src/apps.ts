// The Apps section's list, apart from the widgets so it can be tested: each
// installed app, by name, and whether it can be removed.

/** Settings' own id: it can't remove itself. */
export const SETTINGS_APP = "org.moxon-os.settings";

/** One installed app's row. */
export type AppRow = {
  id: string;
  name: string;
  version: string;
  /** False for the apps that came with the system: its next start would install them again. */
  removable: boolean;
};

/** The rows for the installed apps' documents (`App`), by name. */
export function appRows(docs: { data: Record<string, unknown> }[]): AppRow[] {
  const rows = docs.flatMap(({ data }): AppRow[] => {
    if (typeof data.id !== "string") return [];
    return [
      {
        id: data.id,
        name: typeof data.name === "string" ? data.name : data.id,
        version: typeof data.version === "string" ? data.version : "",
        removable: data.system !== true && data.id !== SETTINGS_APP,
      },
    ];
  });
  return rows.sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
}

/** A row's second line: its version, and where it came from. */
export function appDetail(row: AppRow): string {
  const version = row.version ? `Version ${row.version}` : "";
  const origin = row.removable ? "" : "Came with the system";
  return [version, origin].filter(Boolean).join(" · ");
}

/** What the dialog says before removing `row`. */
export function removeWarning(row: AppRow): string {
  return `${row.name} is closed and removed, with its permissions and any changes made to its look. The documents it worked on stay, and other apps can still open them.`;
}
