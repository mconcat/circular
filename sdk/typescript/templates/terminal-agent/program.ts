import { agent, tap } from "@circular/core";

const terminal = agent({
  harness: "claude",
  transport: "pty",
  result: "bytes",
  capabilities: { Edit: { approval: "required" } },
  instructions: "When asked to change this pipeline, first read EDITING.md and current.ts in your node folder and follow EDITING.md.",
}).at(540, 0).size(800, 600);
export { terminal as agent };

terminal.in.keys.mount("agent", "request");

export const activity = tap().view("transcript", { heading: "Activity" })
  .at(1400, 60).size(480, 480);
terminal.out.record.into(activity);
