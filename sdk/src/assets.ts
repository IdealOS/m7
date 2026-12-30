// The files an app ships with in its assets/ folder, such as images.
// tools/build-app.ts builds each one's SHA-256 into the bundle, and installing
// stores them as blobs the app may read, so an `image` node shows one by hash:
//
//   image({ blob: asset("back.png"), w: 72, h: 100 })
//
// The same hash in many nodes is one picture, decoded and uploaded once.

/** Asset names to their SHA-256s, which app-host sets from the app's dist/sources.json (tools/build-app.ts). */
declare const __MOXON_ASSETS__: Record<string, string> | undefined;
/** Its name in an app-host from before SDK 0.2. */
declare const __IDEALOS_ASSETS__: Record<string, string> | undefined;

function all(): Record<string, string> {
  if (typeof __MOXON_ASSETS__ !== "undefined") return __MOXON_ASSETS__;
  return typeof __IDEALOS_ASSETS__ === "undefined" ? {} : __IDEALOS_ASSETS__;
}

/** The blob hash of asset `name` (a file in the app's assets/ folder). */
export function asset(name: string): string {
  const hashes = all();
  if (!Object.hasOwn(hashes, name)) throw new Error(`no asset "${name}": put the file in the app's assets/ folder`);
  return hashes[name];
}

/** The names of the app's assets, in name order. */
export function assetNames(): string[] {
  return Object.keys(all()).sort();
}
