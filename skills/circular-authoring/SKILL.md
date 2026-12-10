---
name: circular-authoring
description: Build, modify, save and load Circular pipelines with the local TypeScript SDK.
---

# Circular SDK authoring

**Inside the pipeline.** If your agent has `Edit`, read `EDITING.md` and the current program in its node folder. Write the change in `edit.ts` there, even when the harness starts in a separate working folder. At the end of the turn the executor captures that entry and submits it for evaluation. The evaluator reads its child modules from the node folder.

**Outside Circular.** Run `circular pipeline list --state "$STATE"` to find the ProjectId the user named. If the user wants a new pipeline, `circular pipeline create --state "$STATE"` prints its ProjectId. Open the chosen pipeline with `circular edit --state "$STATE" --pipeline "$PIPELINE"`. In the session directory, read `current.ts` (or `current/main.ts` and its modules) and write `proposal.ts`. The printed commands select that file with `--program`. Use `--dry-run` to check it and `--approve` when the user approves. Keep pipeline edits in the named state directory.
Never read, copy, print, or move credentials. Never change environment variables
to select behavior. Do not access another application’s state directory.
Harness authentication belongs to the user's CLI. Do not call a real AI provider for a test.

Use `@circular/core` to author pipelines, `@circular/client` to establish an owner-local
session, `@circular/authoring` to execute code, and `@circular/generator` to reconstruct SDK
source. The daemon’s `actor.catalog` lists 19 actor types, including `text` and `webhook`. Constructor aliases share the same catalog entries.
Use the published configuration types and named `.in` and `.out` ports. Give each actor in a source module its own named export. Inside an exported template function, give each actor its own local binding, including a final tap with no downstream wire.
Write config values as literals. A reference to a string constant, string concatenation or interpolation produces `authoring.prepass.config-not-literal`. Use `ref` for a supported outlet reference.
Use a CEL string or a supported single-expression arrow function for map/filter. Check
local package declarations and actor admission diagnostics instead of inventing ports or
configuration.

## Presentation and `.view()`

Use `.view(kind, config)` for a card body heading, count label, column projections, caption,
recorded total, the closed body roles `title`, `status`, `value`, the closed choices
`side`, `rows` and `spark`, and `tones`, which colours the messages that reach the actor by their kind
(`at` selects the kind in each recorded arrival's body, and `kinds` pairs a kind's text with one of
`request`, `pass`, `block`, `change`, `human`, `signal`).
Type defaults and actor overrides use one vocabulary in `@circular/core`.
Omit a key to inherit its default. Set it to null to remove the default.
See [Presentation and `.view()`](../../reference/presentation.md) for the keys,
field paths, resolution rule and examples.

## Config references

Use `ref(handle.out.port)` from `@circular/core` in a config field to hold that outlet's
last emission. The SDK emits the existing `configRefs` declaration field. Until the first
emission, the actor waits with `config_unresolved`. The daemon rejects an incompatible Shape at
commit. `replaceConfig` preserves references at omitted slots and removes a reference
when that slot receives a constant.

```ts
import { text, agent, ref } from "@circular/core";
export let text1 = text({ text: "Keep answers concise." });
export let worker = agent({
  harness: "claude", result: "bytes", instructions: ref(text1.out.text),
});
```

## Process tools run with a scrubbed environment

For a `tool_executor` tool with `effect: "spawn"`, set `program` to the absolute path of an
executable. The child environment is scrubbed: HOME and
PATH are not inherited. Use absolute paths for the interpreter and every subprocess
inside a tool script too; do not rely on shell startup files, $HOME, or PATH lookup.
Test your own tool locally with `env -i /absolute/path/to/tool` and the intended input
before deployment.

A call on the tool_executor `call` inlet is `{ id, tool, arguments }`. `id` is non-empty
Bytes (a String is taken as its UTF-8 bytes) and comes back as the result's `call`. `tool`
is a key of the actor's `tools` config. `arguments` is Bytes or a String: it is the standard
input of a `spawn` tool and the contents of a `file_write` tool, and `file_read` does not
read it. A malformed call with a readable `id` receives an Err result with the
`input_out_of_domain` processing cause. Without a readable `id`, the original input is recorded
as a rejected input with reason `input_out_of_domain`. A call to an undeclared tool returns Err with
`domain_rejected`. An agent's `tool_request` outlet already emits the call shape.
To build a call on a wire, map to CEL bytes literals:
`alerts.out.transition.map("{'id': b'rollback-1', 'tool': 'flag_reset', 'arguments': b''}").into(tools.in.call)`.
The `result` outlet emits an Ok or Err envelope. Ok carries `{ call, effect, value }`.
For a file read, `value` contains the bytes read. For a file write, it gives the number of bytes written.
For a spawned process, it contains `{ exit, stdout, stderr, egress_denied, truncated }`.
The result keeps the first 65,536 bytes of each output stream. `truncated` is `true` if either
stream exceeds that limit and `false` otherwise.
Err carries `{ call }` or `{ call, effect }` and keeps the failure reason in
the envelope; it has no `ok`, failure-string `value` or `detail` field in its body.
Connect it directly to `agent.tool_result` for the round trip, or use `match` to split
Ok and Err for other consumers. `actor.events` exposes the emission's required `result`
as `[UInt(1)]` or `[UInt(2), reason]`. A tool_executor whose tools use `file_read`,
`file_write` or `spawn` needs the matching `capabilities` entry — `FsRead` and `FsWrite`
with `approval` and absolute `roots`, `ProcessSpawn` with `approval` — and the daemon
refuses the declaration without it. A spawned program has no network unless its
`ProcessSpawn` grant lists destinations in `egress` (`host`, `host:port` or `host:*`). It
reaches them only through the proxy in its `HTTP_PROXY` and `HTTPS_PROXY`. On success,
`egress_denied` lists the destinations that proxy refused. An Err result has no `value`;
the call's recorded failure keeps those refusals as `boundary_denied` entries in the journal.

## Use a bound agent harness name

Read the bindings saved for the state directory with `circular harness list --state "$STATE"`.
Query `agent.harnesses` on the pipeline's session for its applied bindings.
Use the reported name verbatim in `agent({ harness: ... })`. Do not translate a CLI name
into another harness name. Write `agent({ harness })` (and optional `result`, `transport`, `model`,
`instructions`, `tools`, or `capabilities`) for agent turns. Codex and Claude
agents hold a session across turns. Pi holds a session on its default terminal transport.
With `transport: "pipe"`, pi starts a process per turn. Session progress,
permissions and questions arrive on `record`, Circular tool calls on `tool_request`, and
final output on `result`. The TypeScript declarations include the agent’s `control` inlet for `interrupt`, `steer`,
`answer` and `decide`. Read the
[agent reference](../../reference/actors/agent.md#spawn-session) before authoring controls.
The examples below use local actors and do not invoke a provider.
Each row of `agent.harnesses` on the pipeline’s session lists the program in use by that
pipeline (`program`) and the one saved in the state directory’s `config.toml` (`saved`). Either
can be null. The `application` field reports the outcome of applying the last saved request the
pipeline received.
`application.request` lists the request’s `program`, `settings` and `pool`. It is null for the binding read when the pipeline opened. Immediately after a bind, `application` may still describe the previous binding. A row is not
proof that a provider can run.

In any project, opening a root with no authored commit shows first-run setup on the floating canvas.
The owner chooses the central agent’s harness in **Harness** and presses **Start** there unless
the version or sign-in check needs attention. For an unsupported version, **Start** is disabled.
Run the displayed update command when available, then press **Refresh** to check the installed
version again, or use **Choose…** to select a compatible executable. For a signed-out program,
**Next** opens **Sign-in**. Sign in, press **Refresh**, then **Start**. Setup refreshes the harness path, lists programs and binds eligible executables.
Discovery fills missing bindings and skips unsupported candidates for other harnesses.
Using **Choose…** to select a different executable replaces the saved path for that harness.
Setup then deploys `terminal-agent` with the selected harness, followed by `getting-started`. The shortcuts open once afterward (**?** reopens them).
If the path read fails, setup continues with binding and deployment. **File ▸ Project Settings…** shows the reason
and cause, and the pipeline line at the bottom left of the canvas shows the reason until **Refresh** there reads
the path successfully. Use Project Settings to change a harness program or its home.

A harness binding is a setting for the state directory and is separate from pipeline declarations. Bindings are absent from the
program, edit requests and journal. You can deploy an agent before binding its harness. A session opening or invocation waits until the program is bound.
The owner can bind one from a terminal:
`circular harness bind <name> --program <absolute path> --state /absolute/home/state`.
On the default canvas, press the agent’s name and hold **Bind** to use the detected program.
For `harness_version_unsupported`, update the executable and press **Refresh** on the
actor to recheck and bind a compatible program, or use **Choose…** to select one.
Open **File → Project Settings…** to review project harness bindings.
The bind command and the app’s **Bind** button both send `SetAgentHarness` on a daemon session. The daemon checks the name and program, writes the entry under
`[agent] harnesses` in `config.toml`, then sends the binding to each pipeline. An accepted
response means the binding was saved. Each pipeline reports whether it applied the change in
its own `agent.harnesses` rows.
`circular harness unbind <name> --state /absolute/home/state` removes the entry.
`circular harness list --state /absolute/home/state` shows one row per name. The Program
column shows the path saved in `daemon.harnesses`, or the discovered path (`found`) if the
name is unbound. With `--json`, the CLI returns `bindings` and `candidates` separately. The Login column shows the daemon’s sign-in check results for each program. The
check runs inside the same boundary as a turn and may write the harness’s own files in its
login home. Run bind or unbind only on the owner's instruction, with the exact owner-provided name
and absolute program path. Start the daemon with `circular daemon start --state /absolute/home/state`, or register
the LaunchAgent for that state directory with `circular daemon install --state /absolute/home/state`.
Those commands manage the daemon only; neither installs nor logs into an
agent CLI, and neither creates an AgentHarness capability by itself.
`circular daemon uninstall --state /absolute/home/state` removes that LaunchAgent.
An agent actor can be standing without a harness binding. Its harness calls wait for a binding.
While a call waits, the actor’s `pipeline.health` row shows `waiting` with reason
`harness_unbound`. Session openings wait even before a first turn. A binding change reaches an
open spawn session at its next turn: a running turn finishes on the old binding, and the next
turn restarts the harness process on the new one, records a `notification` with reason
`rebound` (a pool account change records `account_selected` instead), and resumes the same
conversation, or records `resume_refused` and starts a new one when the new home does not have
it. A `transport: "pty"` session applies the change at its next opening; a per-turn invocation
takes it on the next invocation.
Codex and Claude declare `home` as a harness binding setting, with choices `user` (current
default) and `circular`. Codex inherits its user home's login, MCP servers and model settings.
Before opening the Codex terminal, Circular writes any missing or changed trust hashes for its session-flag hooks to the selected home's `config.toml`.
Claude uses the chosen home with hooks disabled and `--strict-mcp-config`. The separate
Codex `circular` home needs a login there; Claude's boundary also permits the macOS login
keychain. On the owner's instruction, select it with
`--setting home=circular` on `harness bind`, or `settings: { home: "circular" }` in
`setAgentHarness`. Do not put `home` in actor config or copy credentials. The
[reference](../../reference/actors/agent.md#harness-binding-and-home) gives the user's login
commands and exact paths.
After binding, query `agent.harnesses` to read the names back. A rejected query
means bindings are unknown, not empty. After deployment, read arrivals to inspect recorded
input and `pipeline.health` for actor health folded from recorded health transitions.

The `reference` harness name is valid only when the daemon was started with `--reference-agent`. It is a
test harness, not an installation default, and agent.harnesses does not enumerate
that command-line fixture. Never substitute reference when the list is empty.

When calling `establish`, specify the target in `hello.target`. The session uses that target throughout.
`{ kind: "Pipeline", project }` opens one pipeline; `project` is its 32-byte ProjectId, which
`circular pipeline list --state /absolute/home/state` prints as 64 lowercase hex characters and
`pipeline.roots` lists on a `{ kind: "Daemon" }` session. Nothing picks a pipeline when the target
is omitted: the daemon refuses that Hello. The CLI commands that read or change a pipeline
(`circular edit`, `circular template deploy`) take the same value as `--pipeline <hex>`.
For owner-local authoring, explicitly pass
`hello: { target, requestedRoles: [1n, 4n, [2n, []]] }` when calling `establish`.
These are Reader, Operator, and root Writer in canonical Value byte order.
Omitting `hello.requestedRoles` sends an empty role request; it does not grant authoring access.
If the daemon refuses Hello, `ESTABLISHMENT_REJECTED` displays its code, message, and optional hint.
The error's `cause` preserves the original rejection object. Correct the request using that diagnostic.

The following five examples show how to connect ports. They do not call a provider.

1. An actor's primary output feeds the next actor's primary input.

```ts
import { input } from "@circular/core";
export let source = input({ label: "request" });
export let observed = source.tap();
source.mount("request", "request");
observed.mount("observed-input", "result");
```

2. Select a named output explicitly.

```ts
import { input } from "@circular/core";
export let source = input({ label: "request" });
export let router = source.route({ cases: { urgent: "event.urgent == true" } });
export let observed = router.out.urgent.tap();
source.mount("request", "request");
observed.mount("urgent", "result");
```

3. A constructor can receive its upstream source as an inline input.

```ts
import { text, tap } from "@circular/core";
export let sample = text({ text: "sample", emit_on_start: true });
export let observed = tap({ event: sample });
observed.mount("sample", "result");
```

4. A multi-input actor wires named inlets explicitly.

```ts
import { input, alert } from "@circular/core";
export let metrics = input({ label: "metrics" });
export let highCpu = metrics.alert({ when: "event.cpu > 0.9", recovery_delay: 5000n });
metrics.mount("metrics", "request");
```

Each input value carries a numeric `cpu` field. Emit an event above threshold to transition `highCpu.out.state`.

5. Connect an existing named output to an existing named input.

```ts
import { input, tap } from "@circular/core";
export let source = input({ label: "values" });
export let relay = source.tap();
export let observed = tap();
relay.out.event.into(observed.in.event);
source.mount("values", "request");
observed.mount("values-out", "result");
```

For an agent declaration, read [agent](../../reference/actors/agent.md) and the reported harness names.
For a Claude, Codex, agy or opencode spawn agent, set `model` to select a model or omit it to use the harness default.
Pi accepts `model` on PTY and rejects it on pipe.
For spawn, the required config key is `harness`. With `result: "bytes"`, the actor keeps the
harness bytes. This is also the default if you omit `result`. With `result: "json"`, it parses
a single strict JSON value for downstream actors.
On Claude and Codex pipe, `result: "json", result_schema: { ... }` requests harness-enforced JSON Schema and uses
the same strict JSON decoding. `result_schema` is rejected when `result` is `"bytes"`.
Circular checks the object form, while the harness checks the schema contents.
Without `transport`, an agent opens the transport its harness declaration names in
`[session] default`, or `pipe` when it names none. Claude, Codex, agy, opencode and pi default to `pty`.
Use `transport: "pipe"` for `result_schema` on Claude, Codex or pi.
For Codex, use `transport: "pipe"` with `approval: "required"` or `"control"` because its terminal rejects both with code 37.
Pi accepts the schema on pipe without passing it to its process.
agy and opencode reject `result_schema` on both transports (code 37).
Codex and opencode accept Circular `tools` on both transports.
For a Claude, agy or pi agent with a non-empty `tools` list, set `transport: "pipe"`.
On its default terminal, pi rejects a non-empty `tools` list or a `result_schema` with code 37.
Pi accepts `capabilities.Edit` on PTY and rejects it on pipe.
For session harnesses, `approval: "required"` holds each permission's allow reply for a canvas decision,
`"control"` awaits a `decide` with the permission's `gate` and `request`, and `"none"` replies
allow. On pipe, pi retains invocation-level `required` approval and has no control permission stream.

Press the agent’s name in its scope to review pending requests.

## Choose how to branch

Connect an outlet to several destinations when more than one branch may use the same event. Each destination can filter its own input. For mutually exclusive cases, `route` sends the event to one case outlet or to `unmatched`. An event with `level: "error"` and `ms: 1200` matches both filters below.

```ts
import { input } from "@circular/core";
export let events = input({ label: "events" });
export let failures = events.filter("event.level == 'error'").tap();
export let slow = events.filter("event.ms > 1000").tap();
events.mount("events", "request");
failures.mount("failures", "result");
slow.mount("slow", "result");
```

The prepass lowers supported synchronous single-expression arrow functions with one payload
parameter to CEL. It refuses block bodies, captured variables, calls and other unsupported
callback syntax. Literal CEL strings also work. Inside a map or filter string the arriving
value is named `event`, whatever the inlet is called; no other name is declared,
so `value.level` or `notification.title` is refused at admission.

`arrival.scan` with a branch’s registered mount name reads its recorded data arrivals
**before** preprocessing. It omits `_lifecycle` arrivals. A filtered-out value still appears
there. The row's `result` is its recorded envelope before preprocessing, so it does not
report whether the filter passed. To observe only what passed the `failures` filter, connect another tap to the output of `failures` and scan a root result mount on that second tap.

When editing a deployed pipeline, import what you need from `circular:current` and write only the change. Running the edit applies those
changes and leaves anything it omits unchanged. Do not copy the current program file into
your program; that file is read-only. After an approved commit, `circular edit` regenerates
the session’s current projection from the daemon. In this external session, `previous` names the reconstruction from before the commit, `current` the refreshed copy, and `program` the exact entry preserved with its modules in `approval-…/submitted/`. A rollback applies `previous` against a fresh anchor. An actor added since that copy was made stays in the pipeline unless the edit removes it.
After adoption, the host removes the submitted modules if their entry was in the session directory itself. It restores the starter comments only if that entry was `proposal.ts`. If reconstruction fails, it removes that
projection and returns an error; the commit remains accepted. After a direct deploy, open
a fresh `circular edit` session to read a new copy.

The host exposes the current state through the virtual module `circular:current`. Use named exports,
for example `import { count } from "circular:current"; count.setFlags({ bypass: false,
mute: true, pause: false });` when count exists. The host also supplies the named `current`
namespace for key-based lookup. Do not create a disk package named circular:current or
assume an arbitrary actor name exists. Load a complete fresh snapshot before each execution.
Actor flags apply in order. `pause` stops input consumption. On an actor that supports `bypass`, an input passes through without invoking the hook. `mute` discards ordinary emissions and passes errors, including during bypass.
`count.replaceConfig({ ... })` replaces the entire config, like **Configure** in the actor’s window. Supply every key you intend to keep. A refusal carries the daemon's diagnostics.
`count.remove()` sends one RetireActor, the same verb as the canvas Delete. The daemon
retires the actor with its wires, its child scope and everything in it, and the export
mounts in the edited scope that name the actor or an actor inside it.
To move existing actors, pass their `actorId`s and the destination scope handle's `id`
to `moveToScope` from `@circular/core`:
`import { current } from "circular:current"; import { moveToScope } from "@circular/core";
moveToScope([current.actor("count").actorId], current.scope('[{"name":"grp"}]').id);`.
This example requires `count` and `grp` in the current snapshot. The scope key is its
snapshot `scope.value` as JSON with sorted object keys. The daemon updates the wiring across
the scope boundary. In the next snapshot the actor key is `grp/count`. A moved actor starts anew
at its new key: its hook state (such as a timer's sequence) does not carry over, and the old key's
health row stays stopped.

By default, a wire delivers its value after 200 milliseconds. Its `delay` is expressed in rational
seconds and defaults to `{ num: 1n, den: 5n }`. The canvas animates the value along the wire
during that delay.
If latency matters, set a zero delay on each wire in the chain, as in
`src.into(sink, { delay: { num: 0n, den: 1n } })`. Do not read a pipeline that went quiet a
moment ago as settled; its wires may still hold values.

A wire is identified by its source port, target port and ordinal. If you omit the ordinal in a
chain or an `into` call, the SDK uses ordinal 0 for that port pair in both a full program and a
`circular:current` snippet. If the wire exists, the line replaces its declaration in place, including the preprocessing steps, delay and policy. Deploying the same line again leaves a single wire. To change an existing
wire’s preprocessing, redeclare it, for example
`import { src, sink } from "circular:current"; src.map("{'v': event.y}").into(sink);`.
A second, parallel wire between the same two ports needs an explicit unused ordinal:
`src.into(sink, { ordinal: 1 })`. If two lines in the same program declare the same wire, the
SDK rejects them with `CIRCULAR_EDGE_ORDINAL_CONFLICT`. Omitting a wire from a program leaves it in place.
To remove it, disconnect its current wire handle. Look up the handle by the wire’s endpoints, as
in
`import { current, src, sink } from "circular:current"; current.edge(src, sink).disconnect();`.
The first argument is an outlet (`handle.out.<name>`, or a handle with a primary outlet), the
second an inlet (`handle.in.<name>`, or a handle with a primary inlet), and
`current.edge(src, sink.in.event, { ordinal: 1 })` picks a parallel wire; an omitted ordinal
is 0. Select a port by its label if it has one, or by its ID otherwise. The handle carries the
physical ID, including for a derived boundary port. A container or replicator with
one outlet uses it by default. For a container with several outlets, `primaryOutput({ topic })`
in the child selects the default. If the wire doesn’t exist, the lookup throws an `authoring.current.lookup-missing` error with the key it searched for. `current.edge(key)` also accepts the wire’s snapshot
`edge.value` as JSON text with the object keys sorted. On a wire handle, `replaceOptions()` changes only the
delay and policy. Passing `preprocess` is refused with `CIRCULAR_EDGE_PREPROCESS_REPLACEMENT`.

From outside Circular, submit the saved program through the CLI after user approval.

```sh
STATE="<absolute-state-directory>"
PIPELINE="<hex>"
SESSION="<session-directory>"
circular edit --state "$STATE" --pipeline "$PIPELINE" --session "$SESSION" --program proposal.ts --approve
```

Use the state directory and session directory for this session. Give the program path relative to the session directory.
The installed host reads the program, performs admission, takes the current authoring
snapshot and sends the program's commands as one edit request. If the connection drops and the
CLI loses the response, it resends the same request once with the same key. If the daemon has
already committed the request under that key, it returns the original answer.
Resending a rejected edit with the same request and key returns the same rejection.
The CLI waits for recorded adoption before reporting success. Report the result and diagnostics. If
the answer is still missing, report the outcome as unknown. The edit may have committed or been
refused. Inject only after successful adoption.

To check a saved program without recording it, run the same command with `--dry-run` in place
of `--approve`. The host sends the program's commands to the daemon's read query
`authoring.edit-admission`. The CLI reports an admission refusal with the diagnostic and exit code it
uses for `--approve`. A dry run writes no journal entry. The daemon checks the baseline
on submission, and the CLI observes adoption after commit.

To check an edit without recording it, use `authoringEditAdmission(session, scope, commands)`
from `@circular/client`. It sends the read query `authoring.edit-admission`. On acceptance,
`value.items` contains the candidate actors' port rows (`actor`, `in_ports`, `out_ports`)
in the target scope and its descendants. The SDK uses `label ?? id` as the port’s authoring
name and `primary` to choose the port for a default wire. This also applies to the edit that
adds a container or replicator. A refusal carries the daemon's code, message
and location. The commit checks the authoring revision and environment. The query measures
the commit frame with an empty `commitId`. If the actual ID makes the frame exceed the wire
size limit, the daemon refuses submission with code 44.

## 1. Mount results and observe arrivals

A commit records a graph; it does not prove that an input was delivered. Declare request
mounts on input boundaries and result mounts on the receiving actors you want to inspect.
`handle.mount(name, role)` binds that role; there is no three-argument mount form.
`arrival.scan` reads an actor’s recorded data arrivals **before wire preprocessing**, including
inputs that a filter rejects. It omits activation, edit and stop arrivals on
`_lifecycle`. Each row includes its receiving `actor`, `index`, `observed_at_ms` and
recorded envelope `result`. Optional `port`, `edge` and `occasion` identify recorded
routing and causes; `approval` or `ticket` publishes recorded approval facts.
Use `envelopeResultReason(row.result)` to read an envelope failure.
To see an actor's output, put a tap after its outlet.
This independent pipeline is the target of the client examples below:

```ts
import { input } from "@circular/core";
export let source = input({ label: "values" });
export let result = source.tap();
source.mount("values", "request");
result.mount("values-out", "result");
```

After applying the pipeline, save the following JavaScript as `observe.mjs` in the edit session directory. Put the helpers below in the same script and the selected action inside `try`. Run it with Node from the installed SDK directory so the `@circular/*` imports resolve. Reading the script on standard input makes Node resolve those imports from that directory.

```sh
(cd "$HOME/.local/opt/circular/current/src/sdk/typescript" && node --input-type=module - "$STATE" "$PIPELINE" < "$SESSION/observe.mjs")
```

For a source installation, use the checkout’s `sdk/typescript` directory with its dependencies installed.

```js
import { randomBytes } from "node:crypto";
import { establish, OWNER_LOCAL_RESOURCE_CEILINGS } from "@circular/client";
import { connectOwnerLocal } from "@circular/client/owner-local";
// requestedRoles [1n, 4n] are Reader and Operator: observation and injection, no authoring.
// process.argv[3] is the pipeline's ProjectId as `circular pipeline list` prints it.
const target = { kind: "Pipeline", project: new Uint8Array(Buffer.from(process.argv[3], "hex")) };
const session = await establish(await connectOwnerLocal({
  root: process.argv[2], socketName: "daemon.sock",
}), { resourceCeilings: OWNER_LOCAL_RESOURCE_CEILINGS, hello: { target, requestedRoles: [1n, 4n] } });
try {
  // Selected observation or injection action from below.
} finally {
  await session.goodbye().catch(() => session.close());
}
```

Pass the absolute state directory and the 64-character ProjectId as the two script arguments. Keep imports at the
module top and helper functions below them. This client does not deploy the program.

```js
// observation-helpers: existing Query / QueryResult and accepted result arm.
function show(value) {
  return JSON.stringify(value, (_key, item) => typeof item === "bigint" ? `${item}n` : item);
}
// An accepted result with no argument is the tag itself (1n); one with an argument is
// [1n, argument]. InjectAck and SubscribeAck take the first shape, QueryResult the second.
function accepted(payload) {
  return payload === 1n || (Array.isArray(payload) && payload[0] === 1n);
}
function requireAccepted(answer, verb) {
  if (answer?.kind?.verb !== verb || !accepted(answer.payload)) {
    throw new Error(show(answer?.payload));
  }
  return answer.payload === 1n ? null : answer.payload[1];
}
async function queryPage(session, name, args, lens) {
  // Any registration may answer More; the daemon decides, not a list kept here.
  // Keep one held correlation, name and args until Complete and echo its cursor.
  // A replay lens is named on every page; without one the read is live.
  const stream = session.hold(name);
  const items = [];
  const issued = [];
  let anchor, cursor, first = true;
  try {
    for (;;) {
      // The first request carries no page, which every registration accepts. A continuation
      // asks for 256 rows; the daemon may return fewer to fit its ceilings.
      const request = cursor === undefined ? { name, args } : { name, args, page: { limit: 256n, cursor } };
      if (lens !== undefined) request.lens = BigInt(lens.correlation);
      await stream.send("Query", "Query", request);
      const answer = requireAccepted(await stream.next(5000), "QueryResult");
      if (!Array.isArray(answer.items)) throw new Error("query items required");
      if (first) { anchor = answer.anchor; first = false; }
      else if (show(anchor) !== show(answer.anchor)) throw new Error("query anchor changed");
      items.push(...answer.items);
      if (answer.terminal === 2n) return { anchor, items, terminal: 2n };
      const end = answer.terminal;
      // The cursor is the daemon's opaque record. Send it back unchanged; never read a
      // position out of it, compare it as a number, or build one of your own.
      if (!Array.isArray(end) || end.length !== 2 || end[0] !== 1n
          || end[1] === undefined || end[1] === null || answer.items.length === 0
          || issued.some((prior) => show(prior) === show(end[1]))) {
        throw new Error("complete query required: " + show(end));
      }
      cursor = end[1];
      issued.push(cursor);
    }
  } finally { stream.release(); }
}
```

Query `arrival.scan` with a root mount name. `query.catalog` describes the accepted arguments in each registration’s `argument` field.
Several registrations — `records` and `actor.events` among them — answer a long result
one page at a time, so treat every query as pageable: More is `[1n, cursor]`, and the next
request repeats the same correlation, name and args with that cursor in `page.cursor`.
If you stop at the first page, later results are missing from your output. `query.catalog` reports each
registration's own `paging` if you need it; the loop above does not need to ask.
A rejection (including code 19, `query result encoding failed`)
is a failure even after earlier pages; never display those pages as a complete projection. Each item is
an object with `role` (which bound export role answered: request, progress, result or error), `kind`
(the recorded origin kind), `origin` (external-origin bytes, or null), `at` (this arrival record's
stamp), `causal_parents` (the recorded stamps that caused it), the receiving
`actor`, its arrival `index`, `observed_at_ms`, and the recorded envelope `result`.
The row includes `port`, `edge` and `occasion` when recorded.
A readable row includes `body` and any recorded `approval` or `ticket`.
If the daemon cannot read an arrival's body, the row carries `body_unreadable: {code, slot}`.
The row omits `body`, `approval` and `ticket`.
The result uses `[UInt(1)]` or `[UInt(2), reason]`, as actor emissions do.
For a readable effect outcome arrival, `body.ok` describes the effect's settlement separately
from the arrival envelope. One query answers every bound
role of that export, so the result whose `causal_parents` carries a request row's `at` is that
request's result. Do not pair a result to a request by position. An empty page can coexist
with recorded `_lifecycle` arrivals. It is not proof of a successful computation.
For live frames, subscribe to `actor.events` **before** sending the input. The existing
subscription client sends Subscribe, Credit and Unsubscribe on one held correlation.
Release a query opened with `session.hold` using `stream.release()`. For a subscription, `await live.close()` waits for the unsubscribe reply when one is due. `live.release()` releases the stream without waiting.
This stream also carries health transitions; inspect its payload and Live/Replay origin
instead of treating every frame as a result. A receive timeout means no frame yet.

```js
// observe-example: run after deploying the values/counts pipeline.
import { openSubscription } from "@circular/client/subscription";
const live = await openSubscription(session, { target: "actor.events", args: null, initialCredit: 8 });
try {
  if (!accepted(live.ack)) throw new Error(show(live.ack));
  await injectValue(session, 11n); // helper in section 2; this is a real input
  const frame = await live.receive(3000);
  console.log(frame === null ? "No frame yet; inspect the arrival page" : show(frame));
  console.log(show((await queryPage(session, "arrival.scan", "counts")).items));
} finally {
  const closed = await live.close(); // null: nothing to close (the open was refused, or the end came first)
  if (closed !== null && !accepted(closed)) throw new Error(show(closed));
}
```

## 2. Inject a value through a request mount

On an agent's `keys` request mount, an Operator can send a `Uint8Array` payload with
`session.interactions.inject({ mount, payload, idempotency })` to record a `keys` arrival.
To type in the agent's PTY session, use `session.interactions.typeKeys({ mount, payload })`
on the same mount. The canvas terminal window uses this call. The SDK sends `TypeKeys`
and reads `TypeKeysAck`. The bytes reach the terminal without recording the batch.
For Codex, send Enter in its own batch after the text because Codex treats text and Enter in one batch as a paste.
For input-line changes and submitted prompts, see [Session observations](../../reference/actors/agent.md#session-observations).
To set the PTY grid, call `session.interactions.resizeTerminal({ actor, cols, rows })` as an Operator.
Use the same `{ scope, local }` address as the `args` of an `agent.signal` subscription.

Send `EventInjection/Inject` to inject a value. The response is `InjectAck`. `mount`, `payload`, and
`idempotency` are its existing fields. `mount` is the mount's address `{ local, scope }`:
its name and the scope it was declared in. A mount declared in the root program has
`scope: []`; one declared in a nested scope module carries that scope's segments in order,
each `[1n, name]`. A bare name string is refused. The key is Bytes, not a number array.
A new user action gets a new key; if deliberately retrying the same action, preserve
that action's original key and payload. Do not automatically retry a timeout.
The mount must already be declared: the values request above accepts this input.

```js
// inject-example: client helper; randomBytes is imported at the client's top.
async function injectValue(session, payload) {
  const request = { mount: { local: "values", scope: [] }, payload, idempotency: randomBytes(16) };
  return requireAccepted(await session.exchange("EventInjection", "Inject", request), "InjectAck");
}
// For injection without a subscription: await injectValue(session, 11n);
```

InjectAck acceptance means the input was accepted. Then inspect the counts with `arrival.scan`
or `actor.events`. A deployment acknowledgement alone does not show that the input arrived.
These observation helpers do not select a provider.

## 3. Pause, and replay recorded history

Pause is a **manual user interrupt**, not a deployment or edit step. Its default mode
is Pause: stop new intake and return without waiting for in-flight work. In-flight effects
can finish during Pause. Their outcomes are recorded but remain unconsumed until Resume.
Force Pause cancels current effects.
Pause applies to the pipeline selected for the session.
Pause on an already paused pipeline is refused; Force Pause on it is accepted and cancels the
turns that Pause left running. Report a refusal as it came back. `mode` is optional and omitting it means Pause; the owner-local session lowers the
two spellings `"Pause"` and `"ForcePause"` for you. Do not send any other mode value.

```js
const paused = await session.exchange("Lifecycle", "Pause", { mode: "Pause" });
if (paused?.kind?.verb !== "LifecycleResult" || !accepted(paused.payload)) throw new Error(show(paused?.payload));
```

Replay is not a second execution and it does not need a pause: the live pipeline keeps running.
`session.replay.start({ from, pace })` opens a **lens** — a reading clock at a recorded
coordinate — on a correlation key of its own. A read goes through the lens only when it names
it: `lens: BigInt(lens.correlation)` in a Query body (records, actor.events, display.rollup,
arrival.scan, pipeline.health, dead.letters, instance.transitions) or `lens` in
`openSubscription` (the records and actor.events subscriptions). Those reads answer with
the same shapes up to the lens position. Reads that name no lens stay live, and opening, moving or
ending a lens does not touch them.
The coordinate is `timeline.at`’s `answer.target` handed back whole — its `stream`, per-actor
`cut` and the `revision_epoch` that owned it. The coordinate has no run-number origin or
position in milliseconds. If any part is missing, the daemon refuses the coordinate.
A cut carries the `project` of the pipeline it was read in, and another pipeline's session
refuses it with code 42.

When replay starts successfully, its `value` contains the lens. `lens.rewind({ to, pace })` moves it backward or
forward (the same coordinate with a new pace is a speed change; without `to` only the pace
changes) and `lens.end()` closes it. A pace is `"Free"` (straight to the recorded end),
`"Paused"`, `{ kind: "Step", upto: coordinate }` or `{ kind: "Realtime", num, den }` — a
multiple of the recorded intervals, `2n/1n` being twice as fast. A subscription naming the
lens ends with ResetRequired when the lens moves backward (open it again, naming the lens) and
with TargetGone when the lens ends. Stop on any rejected result and show it.

```js
// replay-example: run only when the user asks to replay this pipeline's recorded history.
import { timelineAtArgsValue, timelineAtFromValue } from "@circular/protocol";
const page = await queryPage(session, "timeline.at", timelineAtArgsValue({ at_ms: 0n }));
const earlier = timelineAtFromValue(page.anchor).target;
function requireReplay(result) {
  if (result?.status !== "accepted") throw new Error(show(result));
}
// The live pipeline keeps running; only the reads that name the lens read the recorded clock.
const opened = await session.replay.start({ from: earlier, pace: "Paused" });
requireReplay(opened);
const lens = opened.value;
try {
  const before = await queryPage(session, "actor.events", null, lens); // history up to `earlier`
  // Play forward at twice the recorded speed; reads naming the lens follow its clock.
  requireReplay(await lens.rewind({ to: earlier, pace: { kind: "Realtime", num: 2n, den: 1n } }));
  console.log(show({ from: earlier, arrivals: before.items.length }));
} finally {
  requireReplay(await lens.end());
}
```

A paused pipeline resumes only by an explicit Lifecycle/Resume action with an empty
request body. Do not call Pause automatically around ordinary edits or around a replay.

```js
// resume-example: run only when the user asks to resume a paused pipeline.
const resumed = await session.exchange("Lifecycle", "Resume", {});
if (resumed?.kind?.verb !== "LifecycleResult" || !accepted(resumed.payload)) throw new Error(show(resumed?.payload));
```

To save a program, write its SDK program file inside the state directory. Loading means reading
that file and executing it through the installed host again. Files are not deployments.
Preserve the user's saved versions before a substantial change. Do not edit the current
program file; it is read-only.

The SDK generator reconstructs the program in `current.ts`, or in `current/main.ts` and its
scope modules. It uses exported actors, upstream chains, inlet maps and `into` for explicit
wire attributes. It is read-only: do not run it or copy it. Run the program
containing your changes through the installed host described above. Read a fresh snapshot for the
expected revision and environment.
Concrete scopes reconstruct to current/main.ts and current/scopes/<name>.ts, recursively.
Read every module in that bundle before editing; it is read-only. When you execute a program,
pass its complete entry/modules map to the host.
If a command is unsupported, reconstruction fails with the diagnostic for that command.
To add a nested pipeline, declare `pipelineActor({ source: "scopes/<name>.ts", in: [...], out: [...] })`
and write the child as its own module whose `projectInput` and `projectOutput` topics match
`in` and `out`.
An `input()` or `output()` written in the child module is a port of the container too. The parent's
`in` and `out` do not name it, and the reconstructed program prints it as `projectInput` or
`projectOutput` with its label in `in` or `out`.
Give every actor, including the child's boundary actors, its own exported
binding, and pass the complete entry/modules map to the host. The `pipeline_actor` reference
page has a two-file example. The function `template` form's children do not appear on the
canvas in this release.

To add actors to an existing nested pipeline, write two files. Use `proposal.ts` as the external session entry, or `edit.ts` in the agent’s node folder. Place `scopes/` beside that entry. In the entry file,
declare the existing container again and export it under its name in `current/main.ts`. The
daemon then updates that container instead of adding another one. Its `in` and `out` list only the
boundaries the new child module declares; the boundaries and actors already in the scope are not
repeated and stay as they are. Inside the child module, `"circular:current"` resolves to the
actors already in that scope. The child is a new file, not a copy of the module in
current/scopes/: the container is matched by its export name, not by a module path. In this
example, `orders` is the existing container and `order_input` is an actor in its scope.

```ts proposal.ts
import { pipelineActor } from "@circular/core";
let container = pipelineActor({ source: "scopes/order-tap.ts", in: [], out: ["order-tap"] });
export { container as "orders" };
```

```ts scopes/order-tap.ts
import { order_input } from "circular:current";
export let order_relay = order_input.tap();
export let order_tap = order_relay.out.event.projectOutput({ topic: "order-tap" });
```

The tap relays what `order_input` emits, and `order-tap` becomes a new output of the
container. Submit the entry using the procedure for your session. The host reads the child module from `scopes/` beside the entry.

To expose the output as a result mount, add `order_relay.out.event.mount("order-tap", "result");` to the child module. `projectOutput` exposes `order-tap` for wires in the parent. The mount belongs to the child scope. To query arrivals with `arrival.scan`, connect a receiving actor in the root to the container output and scan a mount on that receiver.

If the daemon does not answer, opening the edit session fails. Report incomplete snapshots
and unsupported declarations with the diagnostic the daemon or generator returned.
