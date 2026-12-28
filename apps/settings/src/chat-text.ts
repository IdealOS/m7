// What the Chat section says about chat accounts, and what signing in to one takes. Apart
// from the widgets so it can be tested.

import type { ChatSignInParams, ChatSignInWith, ChatStatus, Doc } from "@idealos/sdk";
import { whenText } from "../../../sdk/src/date.ts";

/** The chat services whose accounts are added here, by kind, and what they're called. */
export const KINDS: Readonly<Record<string, string>> = { matrix: "Matrix", dummy: "Made-up friends" };

/** The server to start with, by kind: the one most accounts are on. */
export const USUAL_SERVER: Readonly<Record<string, string>> = { matrix: "matrix.org" };

/** `ChatAccount.service` for a Mac's messages, which have a part of their own. */
const MAC = "imessage";

const text = (v: unknown): string => (typeof v === "string" ? v : "");

/** The accounts to list, by who they are. */
export function listed(accounts: readonly Doc[]): Doc[] {
  return accounts.filter((a) => a.data.service !== MAC).sort((a, b) => text(a.data.user).localeCompare(text(b.data.user)));
}

export function kindName(kind: string): string {
  return KINDS[kind] ?? kind;
}

/** The line under an account: its network, and how it is. */
export function accountLine(a: Doc, now: number, locale?: string): string {
  const { service, signedOut, error, syncing, lastSync } = a.data;
  const how = signedOut
    ? "Signed out"
    : error
      ? `Can't sync: ${text(error)}`
      : syncing
        ? "Syncing…"
        : typeof lastSync === "number"
          ? `Synced ${whenText(lastSync, now, locale)}`
          : "Signed in";
  return `${kindName(text(service))} · ${how}`;
}

/** What's typed to sign in. */
export interface SignInForm {
  server: string;
  user: string;
  password: string;
}
export const EMPTY_SIGN_IN: SignInForm = { server: "", user: "", password: "" };

/** Which fields are asked for: the password only once the server has said it takes nothing else. */
export function fieldsFor(how: ChatSignInWith, needsPassword: boolean): (keyof SignInForm)[] {
  if (how === "companion") return [];
  if (how === "user") return ["user"];
  return needsPassword ? ["server", "user", "password"] : ["server"];
}

/** What's sent to sign in, or what's missing. */
export function signInParams(form: SignInForm, fields: readonly (keyof SignInForm)[]): { problem: string } | { params: ChatSignInParams } {
  const missing = { server: "Type the server's name.", user: "Type your user name.", password: "Type your password." };
  const params: ChatSignInParams = {};
  for (const f of fields) {
    // A password may start or end with a space.
    const v = f === "password" ? form[f] : form[f].trim();
    if (v === "") return { problem: missing[f] };
    params[f] = v;
  }
  return { params };
}

/** What a failed sign-in says. */
export function signInFailed(code: string, message: string): string {
  if (code === "no_such_service" || code === "service_gone") return "That chat service isn't running.";
  return message;
}

/** What a failed verification says. */
export function verifyFailed(code: string, message: string): string {
  if (code === "no_such_service" || code === "service_gone") return "That chat service isn't running.";
  if (code === "not_found") return "This account isn't signed in any more.";
  return message;
}

/** Whether `account` still has to show that this device is its user's. */
export function unverified(status: ChatStatus | undefined, account: string): boolean {
  return status?.accounts.find((a) => a.account === account)?.verified === false;
}

/** Whether `service` is one to add accounts to here. */
export function canAdd(status: ChatStatus | undefined): boolean {
  return status !== undefined && status.sign_in !== "companion";
}
