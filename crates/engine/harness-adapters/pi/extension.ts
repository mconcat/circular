import { spawn } from "node:child_process";
import type { ExtensionContext, ExtensionEvent } from "@earendil-works/pi-coding-agent";

const [program, ...args] = {hook_argv};
const events = {events};
const callbacks = new Set<string>({callbacks});

function relay(frame: object, signal?: AbortSignal): Promise<unknown> {
  return new Promise((resolve, reject) => {
    const child = spawn(program, args, { stdio: ["pipe", "pipe", "inherit"], signal });
    let output = "";
    child.stdout.setEncoding("utf8").on("data", chunk => { output += chunk; });
    child.once("error", reject);
    child.stdin.once("error", reject);
    child.once("close", code => {
      if (code !== 0) return reject(new Error("hook relay failed"));
      try { resolve(JSON.parse(output)); } catch (error) { reject(error); }
    });
    child.stdin.end(JSON.stringify(frame));
  });
}

type Handler = (event: ExtensionEvent, ctx: ExtensionContext) => Promise<unknown>;

export default function circular(pi: { on(name: string, handler: Handler): void }) {
  let completion: { answer: string; stopReason: string } | undefined;
  for (const name of ["agent_end", ...events, ...callbacks]) {
    pi.on(name, async (event, ctx) => {
      if (event.type === "agent_end") {
        const last = event.messages.findLast(message => message.role === "assistant");
        completion = last && {
          answer: last.content.filter(part => part.type === "text").map(part => part.text).join(""),
          stopReason: last.stopReason,
        };
        return;
      }
      const frame = { ...event, session: ctx.sessionManager.getSessionId() };
      if (event.type === "agent_settled") {
        Object.assign(frame, completion);
        completion = undefined;
      }
      if (callbacks.has(name)) return await relay(frame, ctx.signal);
      await relay(frame);
    });
  }
}
