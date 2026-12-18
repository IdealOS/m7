// Remote files, through the `remote` service (it needs the `service:remote`
// grant): files on other machines, over SSH, opened as TextDocuments that
// remoted writes back as they change.
//
//   const { public_key } = await remote.key();          // for authorized_keys
//   const probe = await remote.probe("box.local");      // show probe.fingerprint
//   const server = await remote.add({ host: "box.local", user: "josh", host_key: probe.host_key });
//   await remote.signIn(server.id, password, true);  // once, if the key isn't taken yet
//   const doc = await remote.open(server.id, "src/main.rs");   // a TextDocument id
//   remote.onStatus(doc, (s) => show(s.state));        // saved, saving, conflict…
//
// The document is the app's to edit like any other; remoted writes its body
// back a second after it last changed. If the file changed on the server too,
// writing stops at `conflict` until `resolve` keeps one side; `theirs` gives
// the server's text to compare.

import { request, stream } from "./bus.ts";
import type { RequestError } from "./bus.ts";
import type {
  AddRemoteServerParams,
  RemoteEntry,
  RemoteKeyResult,
  RemoteListResult,
  RemoteOpenResult,
  RemoteProbeResult,
  RemoteServer,
  RemoteServersResult,
  RemoteSignInResult,
  RemoteSource,
  RemoteState,
  RemoteStatus,
  RemoteTheirsResult,
} from "./protocol.ts";

export type { RemoteEntry, RemoteServer, RemoteSource, RemoteState, RemoteStatus };

/** The device's SSH public key, one `authorized_keys` line (made on first use). */
export async function key(): Promise<RemoteKeyResult> {
  return request<RemoteKeyResult>("remote", "key", {});
}

/** The servers added so far. */
export async function servers(): Promise<RemoteServer[]> {
  return (await request<RemoteServersResult>("remote", "servers", {})).servers;
}

/** A server's host key and its fingerprint, for the user to check before `add`. */
export async function probe(host: string, port?: number): Promise<RemoteProbeResult> {
  return request<RemoteProbeResult>("remote", "probe", port === undefined ? { host } : { host, port });
}

/** Keep a server, with the host key `probe` showed and the user agreed to. */
export async function add(server: AddRemoteServerParams): Promise<RemoteServer> {
  return request<RemoteServer>("remote", "add", server);
}

/** Forget a server. */
export async function remove(server: string): Promise<void> {
  await request("remote", "remove", { server });
}

/** Sign in to a server once with the user's password (when it doesn't take
 * the device's key yet). With `addKey`, the device's key is added to
 * `~/.ssh/authorized_keys` there, so later logins need no password. The
 * password is used for that one login and never kept. */
export async function signIn(server: string, password: string, addKey: boolean): Promise<RemoteSignInResult> {
  return request<RemoteSignInResult>("remote", "sign_in", { server, password, add_key: addKey }, { timeoutMs: 60_000 });
}

/** A folder on a server (its user's home folder when `path` is left out),
 * folders first. */
export async function list(server: string, path?: string): Promise<RemoteListResult> {
  return request<RemoteListResult>("remote", "list", path === undefined ? { server } : { server, path });
}

/** Open a file: the id of the TextDocument holding it (the same one each time). */
export async function open(server: string, path: string): Promise<string> {
  return (await request<RemoteOpenResult>("remote", "open", { server, path })).doc;
}

/** The file of remote document `doc` as it is on the server now. */
export async function theirs(doc: string): Promise<string> {
  return (await request<RemoteTheirsResult>("remote", "theirs", { doc })).text;
}

/** End a conflict: write the document over the file ("mine"), or take the
 * file ("theirs"). */
export async function resolve(doc: string, keep: "mine" | "theirs"): Promise<void> {
  await request("remote", "resolve", { doc, keep });
}

/** Call `onStatus` with remote document `doc`'s writing state now and at each
 * change. Returns a function that stops listening. */
export function onStatus(
  doc: string,
  onStatus: (s: RemoteStatus) => void,
  onEnd?: (error?: RequestError) => void,
): () => void {
  return stream<RemoteStatus>("remote", "status", { doc }, onStatus, onEnd);
}
