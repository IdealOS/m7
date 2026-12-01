// Run a command to completion without blocking Node's event loop.
//
// qemu-smoke must keep reading QEMU's serial socket while it runs SSH commands
// against the guest. With spawnSync nothing reads it, the socket fills, and QEMU's
// UART blocks writing to it while holding QEMU's global lock. QEMU then stops
// answering SSH, so the SSH command never returns: a deadlock that no timer in the
// script can break, since timers need the event loop too.
import { spawn } from "node:child_process";

export interface RunResult {
  /** The exit code, or null if the command was killed or never started. */
  status: number | null;
  stdout: string;
  stderr: string;
  /** True if `timeoutMs` passed and the command was killed. */
  timedOut: boolean;
}

export interface RunOptions {
  env?: NodeJS.ProcessEnv;
  /** Pass stdout and stderr through to ours instead of collecting them. */
  inherit?: boolean;
  /** Kill the command (SIGKILL) if it hasn't exited after this long. */
  timeoutMs?: number;
}

export function runAsync(cmd: string, args: string[], options: RunOptions = {}): Promise<RunResult> {
  return new Promise((done) => {
    const child = spawn(cmd, args, {
      env: options.env,
      stdio: ["ignore", options.inherit ? "inherit" : "pipe", options.inherit ? "inherit" : "pipe"],
    });
    let stdout = "";
    let stderr = "";
    let timedOut = false;
    child.stdout?.on("data", (c: Buffer) => (stdout += c.toString()));
    child.stderr?.on("data", (c: Buffer) => (stderr += c.toString()));
    const timer =
      options.timeoutMs === undefined
        ? undefined
        : setTimeout(() => {
            timedOut = true;
            child.kill("SIGKILL");
          }, options.timeoutMs);
    const finish = (status: number | null, error = "") => {
      clearTimeout(timer);
      done({ status, stdout, stderr: stderr + error, timedOut });
    };
    child.once("error", (e) => finish(null, e.message));
    // "close", not "exit": it waits for the output pipes to drain.
    child.once("close", (code) => finish(code));
  });
}
