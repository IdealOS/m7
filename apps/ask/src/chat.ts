// Ask's conversations, and what modeld's `chat` says while it answers.

/** The document type a conversation is kept as. */
export const CONVERSATION_TYPE = "AskConversation";

/** The most conversations listed. */
export const MAX_CONVERSATIONS = 500;

/** One message: the person's question, or the model's answer. */
export interface Message {
  role: "user" | "assistant";
  content: string;
  /** The answer was stopped before the model finished it. */
  stopped?: boolean;
  /** How long the answer took, and how many tokens it had. */
  seconds?: number;
  tokens?: number;
}

/** A conversation as the database keeps it. */
export interface Conversation {
  id: string;
  title: string;
  messages: Message[];
  /** Milliseconds since the epoch, when it last changed. */
  updated: number;
}

/** What the model is doing for the question asked. */
export type Phase =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "reading" }
  | { kind: "writing" }
  | { kind: "failed"; message: string };

/** A conversation from a document's fields, or null if it isn't one. */
export function conversationOf(id: string, data: unknown): Conversation | null {
  if (!data || typeof data !== "object") return null;
  const d = data as Record<string, unknown>;
  const messages = Array.isArray(d.messages) ? d.messages.filter(isMessage) : [];
  return {
    id,
    title: typeof d.title === "string" && d.title ? d.title : "New chat",
    messages,
    updated: typeof d.updated === "number" ? d.updated : 0,
  };
}

function isMessage(m: unknown): m is Message {
  if (!m || typeof m !== "object") return false;
  const r = (m as Message).role;
  return (r === "user" || r === "assistant") && typeof (m as Message).content === "string";
}

/** A title from the first question: its first line, cut at about 60 characters. */
export function titleOf(question: string): string {
  const line = question.trim().split("\n")[0]!.trim();
  if (line.length <= 60) return line || "New chat";
  const cut = line.slice(0, 60);
  const space = cut.lastIndexOf(" ");
  return `${(space > 30 ? cut.slice(0, space) : cut).trimEnd()}…`;
}

/** What modeld is sent: the conversation's messages, without what only Ask keeps.
 * A stopped answer is sent as far as it got. */
export function forModel(messages: readonly Message[]): { role: Message["role"]; content: string }[] {
  return messages.map((m) => ({ role: m.role, content: m.content }));
}

/** The phase after a streamed part: `"loading"`, `"writing"` or `{text}`. */
export function phaseAfter(part: unknown, now: Phase): Phase {
  if (part === "loading") return { kind: "loading" };
  if (part === "writing") return { kind: "writing" };
  if (part && typeof part === "object" && "text" in part) return { kind: "writing" };
  return now;
}

/** More of the answer, from a streamed part; "" if the part has none. */
export function textOf(part: unknown): string {
  if (part && typeof part === "object" && typeof (part as { text?: unknown }).text === "string") {
    return (part as { text: string }).text;
  }
  return "";
}

/** A line saying what the model is doing, or "" when there's nothing to say. */
export function phaseText(phase: Phase): string {
  switch (phase.kind) {
    case "loading":
      return "Loading the model… (the first question takes a little longer)";
    case "reading":
      return "Reading…";
    case "writing":
      return "Writing…";
    case "failed":
      return phase.message;
    case "idle":
      return "";
  }
}

/** What to tell the person when `chat` fails, by its error code. */
export function failureText(code: string | undefined, message: string): string {
  switch (code) {
    case "no_model":
      return "No language model is installed yet.";
    case "low_memory":
      return "There isn't enough free memory to load the model now. Close an app or two and try again.";
    case "too_long":
      return "This conversation is too long for the model. Start a new chat.";
    case "not_found":
    case "no_such_service":
      return "The model service isn't running (modeld).";
    default:
      return `The model couldn't answer: ${message}`;
  }
}

/** A short line under an answer: how long it took, and whether it was stopped. */
export function answerNote(m: Message): string {
  const parts: string[] = [];
  if (m.stopped) parts.push("Stopped");
  if (m.seconds !== undefined) parts.push(`${m.seconds < 10 ? m.seconds.toFixed(1) : Math.round(m.seconds)} s`);
  return parts.join(" · ");
}

/** What `chat_status` says can be installed (`install_model`). */
export interface ModelDownload {
  file: string;
  size: number;
  installed: boolean;
}

/** Where installing the model is. */
export type Install = { kind: "idle" } | { kind: "installing" } | { kind: "failed"; message: string };

/** Whether `download` is a newer Moxon model than `model`, the one there now:
 * one Moxon installed earlier, not one someone put there themselves. Ours are named
 * `moxon-…`, or `idealos-…` from before the rename (modeld's `OURS`). */
export function updateAvailable(model: string | null | undefined, download: ModelDownload | null): boolean {
  return !!model && !!download && !download.installed && model !== download.file && /^(moxon|idealos)-/.test(model);
}

/** The line beside the Install button; `update` when a model is there already. */
export function installText(install: Install, download: ModelDownload | null, update = false): string {
  const mb = download ? `${Math.round(download.size / 1_000_000)} MB` : "";
  switch (install.kind) {
    case "installing":
      return `Fetching the model (${mb}) from GitHub…`;
    case "failed":
      return `Installing the model failed: ${install.message}`;
    case "idle":
      if (update) return `A newer model can summarize too: ${mb} from GitHub, in place of the one you have.`;
      return download ? `Install Moxon's model from GitHub: ${mb}, kept on this computer.` : "No language model is installed yet.";
  }
}
