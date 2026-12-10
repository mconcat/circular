import { spawn } from "node:child_process";

const [program, ...args] = {hook_argv};
const events = new Set({events});
const callbacks = {callbacks};
const answers = new Set({answers});
const permissions = new Set({permissions});
const withdrawals = new Set({withdrawals});

function relay(frame, signal) {
  return new Promise((resolve, reject) => {
    const child = spawn(program, args, {stdio: ["pipe", "pipe", "inherit"], signal});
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

export const Circular = async ({client, directory}) => {
  const prompts = new Map();
  const pending = new Map();
  const hooks = Object.fromEntries(callbacks.map(type => [type, async (input, output) => {
    const frame = {type, input, output};
    if (output.message?.role === "user") {
      const queue = prompts.get(input.sessionID) ?? [];
      queue.push(output.message.id);
      prompts.set(input.sessionID, queue);
      frame.prompt = output.parts.filter(p => p.type === "text").map(p => p.text).join("");
    }
    await relay(frame);
  }]));
  return {...hooks, event: async ({event}) => {
    if (!events.has(event.type)) return;
    const {sessionID, id, requestID} = event.properties;
    if (permissions.has(event.type)) {
      const controller = new AbortController();
      const request = {controller, replied: false};
      pending.set(id, request);
      relay(event, controller.signal).then(async ({response}) => {
        if (response && !request.replied) {
          await client.postSessionIdPermissionsPermissionId({path: {id: sessionID, permissionID: id},
            query: {directory}, body: {response}, throwOnError: true});
        }
      }).catch(error => {
        if (!controller.signal.aborted) console.error(error);
      }).finally(() => pending.delete(id));
      return;
    }
    if (withdrawals.has(event.type)) {
      const request = pending.get(requestID);
      if (request) request.replied = true;
      try { await relay(event); } finally { request?.controller.abort(); }
      return;
    }
    let frame = event;
    if (answers.has(event.type)) {
      const queue = prompts.get(sessionID);
      const parent = queue?.shift();
      if (!queue?.length) prompts.delete(sessionID);
      let answer;
      let errorName;
      if (parent) {
        try {
          const {data} = await client.session.messages({path: {id: sessionID}, query: {directory}});
          const assistants = data?.filter(m => m.info.role === "assistant" && m.info.parentID === parent);
          errorName = assistants?.at(-1)?.info.error?.name;
          answer = assistants?.flatMap(m => m.parts).filter(p => p.type === "text").at(-1)?.text;
        } catch (error) { console.error(error); }
      }
      frame = {...event, parent, answer, errorName};
    }
    await relay(frame);
  }};
};
