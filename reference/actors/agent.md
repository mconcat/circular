# agent

Each `agent` runs one declared harness to execute turns.
Circular rejects the retired `peer` actor type, the retired `endpoint` key, and the old top-level `adapter` and `session` keys. It provides no aliases or conversions for them.

`claude`, `codex`, `agy`, `opencode` and `pi` all run turns. Test harnesses are not listed as installable providers.

## Session and transport

An agent accepts one turn at a time. The harness declaration
selects how it runs. Each `[session.<transport>]` table declares a session transport.
A harness can also declare a per-turn process on pipe with `[invoke]`.
The actor's `transport` config selects the transport. If you omit `transport`, the agent uses the harness's `[session] default`
setting, or `pipe` if none is set. Claude, Codex, agy, opencode and pi default to `pty`.
This opens the harness's interactive terminal program on the agent card.
Set `transport: "pipe"` to run without a terminal.

| Harness | Declaration | Execution |
| --- | --- | --- |
| `codex` | `[session.pipe]` | A persistent `app-server` session. |
| `codex` | `[session.pty]` | The interactive terminal program. Circular passes its hooks and the `circular` MCP server as session flags. |
| `claude` | `[session.pipe]` | A persistent process using stream-json input and output. |
| `claude` | `[session.pty]` | The interactive terminal program in a PTY. Its hooks report the session's events. |
| `agy` | `[session.pipe]` | An ACP session over standard input and output. |
| `agy` | `[session.pty]` | The interactive TUI. Its hooks report prompts, tool use and turn completion. |
| `opencode` | `[session.pipe]` | An ACP session over standard input and output. |
| `opencode` | `[session.pty]` | The interactive TUI. A plugin in the node folder reports session events. |
| `pi` | `[invoke]` (pipe) | A process per turn with final text output. Subsequent turns use `--continue` in the node folder. |
| `pi` | `[session.pty]` | The interactive terminal program. An extension in the node folder reports session events. |

The Codex session flags register `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop` and `Interrupt`.
Circular sends prompt text as bracketed paste and submits it with Enter.
In Codex 0.171.0, `/mcp` showed `circular: connected`.

Circular mounts `.circular/extension.ts` in pi's node folder and passes it with `-e`.
The terminal arguments turn off pi's discovery of extensions, skills, prompt templates and context files.
The terminal arguments also pass `--no-approve`.
With that flag, pi 0.83.0 ignores the node folder's project `.pi` files and packages for that run.
It opens the terminal without asking whether to trust the folder.
Without the flag, pi 0.83.0 asks only if the node folder's `.pi` contains settings or resources, or if the node folder or an ancestor other than the home folder contains `.agents/skills`.
On macOS, a node folder under the home folder with no such files opened without the flag.
The extension passed with `-e` still loads with `--no-approve`.
The extension relays `session_start`, `input`, `tool_call`, `tool_execution_end` and `agent_settled` to Circular.
When pi reports a failed turn, for example after a provider key is refused, the session records `progress` with part `unsupported` and text `harness_refused`.
The next event is `turn_stopped` with status `failed`.
Pi's declared network boundary allows connections to `openrouter.ai`, `chatgpt.com` and `auth.openai.com`.
On macOS, with the agent's `model` unset, pi 0.83.0 signed in to ChatGPT (Codex) used its configured default model to answer prompts from the graph and prompts typed in the terminal.
In a separate turn, pi answered with the agent's `model` set to `openai-codex/gpt-5.6-terra`.
At the permission prompt, Approve let the command run and Deny prevented it from running.
After an interrupt, pi answered the next prompt in the same session.
After Force Pause and Resume, pi answered the next prompt.
After a daemon restart, pi recalled its earlier answer in the reopened session with the same ID.
Pi edited its own scope after approval.

On both transports, agy and opencode accept graph input on `turn` and emit the answer on
`result`. Submitting a prompt in an idle terminal window also opens a turn. Its
`prompt_submitted` arrival has `cause: null`. The actor uses that arrival's index as
the cause of its `turn_started` record. In either PTY, a turn-end hook that does not match the
open turn's session or names a different parent message is recorded as `progress` with part
`unsupported` and the hook name as `text`.

Session harnesses report progress and permission requests while a turn runs. Claude also reports questions.
Codex reports questions on pipe. Harness-native tools run inside the harness's process boundary;
Circular tools travel through `tool_request` and return through `tool_result`.
The `tools` policy below applies to those Circular tool calls.

The optional spawn config `instructions: String` holds the text as written. For every
harness that accepts instructions, the engine replaces each `{node_folder}` with the
absolute path to that agent's node folder when it writes the instructions file.
The harness declaration's `[instructions]` table names the file and its arguments.
Claude uses `instructions.md` with `--append-system-prompt-file`. Codex, agy and opencode use `AGENTS.md`.
The harness receives the file when a session opens. Unchanged bytes are not rewritten.
Editing the config supplies the new text at the next opening; removing the slot removes
its derived file there. A harness without `[instructions]`, including pi, is refused at
commit with `ConfigRejected` (code 1) at `instructions`, including when `instructions`
is a reference.

A session harness that declares `[skills]` receives a fresh copy of the public
`circular` skill inside the node folder each time the session opens, even when the
agent has no `instructions`. Claude receives the node folder's `circular/` through
`--plugin-dir`. Codex, agy and opencode read the node folder's `.agents/skills`. This step writes
only inside the node folder, not to the harness settings folders under the user's
home. Pi has no `[skills]` declaration and receives no skill copy.

The optional spawn config `working_folder: String` names one existing folder by absolute
path, without `..`. The harness process starts in that folder, and the process boundary
permits writes there in addition to the node folder. The node folder still holds the
instructions file and the temporary folder. With `capabilities.Edit`, it also holds
`EDITING.md` and the `edit.ts` the engine captures; see [Editing its scope](#editing-its-scope).
The network boundary is unchanged. Without the
key, the harness starts in its node folder. The other writes the boundary permits are listed
under [Harness binding and home](#harness-binding-and-home).

A harness declares the transports that take a working folder in `[working_folder]
transports`. Claude and Codex declare `pty` and `pipe`; agy and opencode declare `pipe`. If the harness takes the selected transport but does
not declare it for working folders, the commit is rejected with code 37 at `working_folder`,
including when the config holds references. This includes `pty` on agy and opencode, and all transports on pi. A transport the harness does not take is rejected first with code 36 at `transport`.
The daemon checks working-folder support at activation only if `transport` is a reference.
The actor records a refused reference value as a rejected input. An agent that has yet to start records
`failed` with reason `activation_failed`. For a relative working folder the detail is
`{code: "agent.invalid_working_folder", slot: "working_folder"}`. When an accepted value
starts the agent, it records `running`. An agent already running keeps its session.
With a literal harness, a literal value that is not a
string holding an absolute path without `..` is rejected at commit with `ConfigRejected`
at `working_folder`; referenced values are read at activation.

The folder is checked each time a session opens, before the harness process starts. The session
records a `notification` and ends with the same reason when the folder does not exist
(`working_folder_missing`), is not a directory (`working_folder_not_directory`), or holds
or lies inside a place the boundary already names (`working_folder_protected`): the state
directory, the pipeline's runtime directory, the selected harness home, the login keychain
file, a host secret path, or another pool account's home.

Adding, changing or removing `working_folder` is a config edit: it starts a new incarnation
and a new session, as described under [Session lifetime and turns](#session-lifetime-and-turns).
That session starts in the new folder with a new conversation. In a `user` home a Claude PTY
session in a working folder shows Claude's trust prompt each time it opens, and the answer is
not kept, as described under [Harness binding and home](#harness-binding-and-home).

### Referencing instructions

`ref(handle.out.port)` from `@circular/core` places an outlet reference in a config field.
The field holds the outlet's last emission. Before that outlet has emitted, the actor
waits with health reason `config_unresolved`. At commit, the daemon rejects a reference whose Shape is incompatible with the field. The source must belong to the same scope; a reference cannot change ports or
capability requirements. At commit, the registration checks what the literal fields determine.
A referenced field counts as present for harness support checks. At activation the
registration checks the values supplied by references. For example, the actor records a referenced `approval` outside its declared values as a rejected input. On first activation,
health records `failed` with reason `activation_failed` and detail
`{code: "activation.config_admission", slot: "approval"}`.
A referenced `harness` can pass commit. When a valid harness name arrives, the agent
still lacks its harness grant and activation fails with `activation.capability_denied`.

```ts
import { text, timer, agent, ref } from "@circular/core";
export let prompt1 = timer({ every: 60000n }).text({ text: "Keep answers concise." });
export let worker = agent({
  harness: "claude", instructions: ref(prompt1.out.text),
});
```

With `ref(prompt1.out.text)`, the SDK records the field path and outlet in `configRefs`
and omits the field from the literal `config`. To declare both at that path, write
`instructions: ref(prompt1.out.text, "Keep answers concise.")`. The second argument stays
in the literal config. Generated current code preserves both arguments when both were declared.
`worker.replaceConfig({ harness: "claude", instructions: "New text" })`
removes the instructions reference. Omitting `instructions` preserves that reference.

### Session lifetime and turns

A session opens when the actor's lifetime starts.
The actor records `session_opened` before sending a turn.
Its `session` field holds an opaque identifier or `null` if the harness first announces the ID in a later hook.
On a fresh Codex terminal, `session_opened` has `session: null`.
Codex sends `SessionStart` with the first prompt.
Both `session_started` and `prompt_submitted` carry the ID.
On the pi terminal, Circular supplies a UUID with `--session-id <uuid>`, so `session_opened` carries the ID.
While opening or running a turn, it holds further turns at the destination inlet.
The inlet's capacity and delivery policy govern those waiting inputs.

After a session ends, the actor stays closed until another `turn` arrives. It accepts that
turn, holds its text in its own state, and opens a session; `session_opened` releases the
text to the harness. If that opening fails, the session's final outcome settles the turn as
listed below, and the session stays closed until the next turn. Reopening has no timer or retry loop.

Daemon restart and Force Pause do not end a session. When either one interrupts the opening or
open session of an incarnation that is not closing, the actor folds that `Interrupted` outcome
and opens the session again with the last recorded session identifier if it has one. The turn that was waiting
is recorded as interrupted and is not sent again. Each recorded interruption opens one session.
A session that ended before the restart, or whose opening was refused or failed, stays closed
until the next turn. On restart, agy and opencode use `session/load` on pipe. On PTY,
agy reopens the recorded session with `--conversation` and opencode with `--session`.

Restarting a fresh Codex terminal before the first prompt records a `notification` with reason
`continuation_unavailable`, cause `session_unannounced` and no `session` field.
The actor opens a new session.
After a turn, a restart resumes the conversation with `codex resume <id>`.
If Codex cannot find the conversation in the selected home, the session records `resume_refused` with the requested ID.
The new conversation's first hook supplies its ID.

The pi terminal reopens the recorded ID with `--session <id>`.
In pi 0.83.0, restarts before and after the first prompt kept the same ID.
When no conversation was saved under that ID, pi created one without reporting `resume_refused`.

When the incarnation is not closing, the session's final outcome leaves health `waiting` with
`session_refused` if it settled with `harness_refused`, or `session_ended` otherwise.
`session_refused` includes refusals before opening (such as a missing working folder or account
preparation refusal), account recheck failures after opening, and bridge refusals that settle with
`harness_refused`. The reason remains through the next opening until `session_opened` arrives.
An interruption by daemon restart or Force Pause leaves neither reason: the reopening keeps only
the reason the interrupted opening already carried. A session closed for Closing or Replacing does
not leave either reason after settlement.
An open session with a dirty input line and no running turn reports
`waiting` with `input_line_dirty` after the session reasons (see
[Session observations](#session-observations)). An open session reports `waiting` with `question_pending` at the same priority when a running turn is waiting for an answer to a harness question. Only one of these two reasons applies at a time. An edit reports `waiting` with `edit_pending`
after that, from the time its captured program is submitted for evaluation until its answer is
folded.
The wait survives session endings and incarnation replacement and clears when its answer is folded.

Reopening uses the last recorded session identifier. If the harness reports that identifier
as missing, the bridge records `resume_refused` **before** attempting a fresh session.
The actor clears the old identifier and emits that refusal on `record`, including when the
replacement opening fails. Other resume failures do not trigger that replacement.

A turn submitted on the wire or by terminal input ends in one of three places:

- Its `turn_completed` arrival: `completed` emits `result`, `failed` answers on `result` with
  a `harness_refused` Err, or the code its harness adapter declares for that refusal
  (`authentication_required`, `quota_exhausted` or `request_limited`), whose body is the
  `turn_completed` event, and `interrupted` emits the event on `record`. With `result: "json"` (with or without `result_schema`), a completed text
  that is not one JSON value in Circular's value space answers on `result` with an
  `input_out_of_domain` Err whose body is the text bytes;
  the turn still ends. A JSON value wrapped in a Markdown code block is not read as JSON.
- A failed submission of that turn, such as `harness_refused` or a transport failure, or a
  submission settled with another outcome kind: it answers on `result` with an Err carrying the
  failure's code, or `input_out_of_domain` for another kind, and releases the turn inlet. A
  submission settled as `Interrupted` answers nothing on `result`. If that turn is still
  waiting, it is recorded as `turn_completed` with `status: "interrupted"` and the turn inlet is
  released; see [Failures and recovery state](#failures-and-recovery-state).
- The session's final `HarnessOpen` outcome. An outcome of another kind answers a remaining
  turn on `result` with an `input_out_of_domain` Err. Otherwise the turn is recorded as
  `turn_completed` with `status: "interrupted"` when the session was interrupted, was closing,
  or ended after it opened. In the remaining cases, a session that ended before it opened
  answers the turn on `result` with a `transport_terminal` Err, and a session that failed
  answers it with an Err carrying the failure's code. With no remaining turn, nothing is
  answered. The actor also records a rejected input with that code if the outcome has another kind or the session ended before opening while the incarnation was not closing. In every other case, only the settlement records the outcome.

After a turn fails with `authentication_required` or `quota_exhausted`, the agent's health is
`waiting` with that reason until a later turn completes. `request_limited`, a refusal without a
declared reason and an interrupted turn leave health unchanged. A wire or terminal turn still
answers on `result` with its Err; a harness-initiated turn emits `turn_completed` on `record`
instead. When an edit starts a new incarnation, its health follows its own turns.
When several waiting reasons apply, health carries the first in this order:
`config_unresolved`, a binding wait (`harness_unbound`, `harness_unusable`, `terminal_unbound` or
`terminal_unusable`), `hook_channel_pending`, `authentication_required` or `quota_exhausted`, then
`session_refused` or `session_ended`, then `input_line_dirty` for a dirty line with no running
turn or `question_pending` for a question the harness asked during the running
turn, then `edit_pending` for an edit submitted for evaluation whose answer is not folded yet.

Each turn command has an actor-local integer `ref`. Its `turn_started`, `turn_completed`
and submission refusal refer to that turn. If the signal has a different `ref`, the actor records the signal as a rejected input with reason `input_out_of_domain`. The current turn stays open. Completed and failed turns answer on `result`. An interrupted turn emits `turn_completed` on `record`.

A harness can also submit a prompt on its own while its session is open and idle.
When the input line has no window input and the submission has neither a wire reference nor a
submit key cause, the agent opens a turn and emits the original `prompt_submitted` on `record`.
Its completion goes only to `record`, including a failed or interrupted completion. A captured
edit follows the same evaluation and approval path as an edit from a submitted turn.

Changing only `capabilities.Edit.approval` keeps the current incarnation and session.
Other config edits start a new incarnation and session immediately. A turn already submitted to the
old session continues there, including its permission requests and decisions, and emits its
result and records before that session closes and is reaped. New turns use the new session.
A session with no unfinished turn closes immediately. Removing the actor closes its session
immediately and records the unfinished turn as interrupted. Restart
records unfinished session effects as `Interrupted`, without resending the interrupted
turn, and the actor reopens a session that had not ended. Pause leaves the session open and
pauses arrival consumption; Force Pause requests an interrupt of the running turn.
For agy and opencode, Force Pause and a `control` interrupt send `session/cancel` on pipe.
On PTY, Circular sends Ctrl+C to agy. For opencode, the node folder's `tui.json` binds
Ctrl+O to `session_interrupt`, and Circular sends Ctrl+O twice.
In opencode 1.19.6, when the startup screen ignored Ctrl+O from Force Pause just after submission,
`turn_stopped` recorded `status: "completed"` and the answer went out after Resume.
On the conversation screen, both Force Pause and a `control` interrupt ended the turn with
`status: "interrupted"`. The bridge cannot tell whether opencode accepted Ctrl+O.

In the Codex terminal, Esc interrupts a running turn.
Codex's `Interrupt` hook records `turn_stopped` with status `interrupted`.
Pause waits for the running turn to end, including when it fails.
Force Pause interrupts it.
When a turn fails inside Codex, for example because the model request was refused, Codex reports program state `error` without a `Stop` hook.
The session records `progress` with part `unsupported` and text `harness_refused`.
It then records `turn_stopped` with status `failed`, empty `text` and no `reason`.
The actor reports `turn_completed` with status `failed`.
A late turn-end hook for the closed turn is recorded as `progress` with part `unsupported`.

In a Claude PTY session the interrupt writes Ctrl+C to the terminal. Claude runs no `Stop` hook for an
interrupted turn. When that Ctrl+C reaches a turn that Claude's hooks opened
(`UserPromptSubmit`) and have not ended (`Stop` or `StopFailure`), the bridge ends that turn
with `turn_stopped` `status: "interrupted"`; a `control` `interrupt` does the same. The bridge
also ends a turn it wrote to the terminal whose `UserPromptSubmit` has not arrived: Claude is
still checking that prompt, and an interrupt during the check keeps the prompt from running.
Claude can return the prompt's text to its input line. If that hook arrives afterwards, the
session records it as `progress` with part `unsupported` and text `UserPromptSubmit`, and the
hook blocks the prompt.

Claude runs no hook either when the user interrupts a turn in the terminal with Esc or Ctrl+C,
including on an approval prompt or while a tool runs. The bridge answers Claude's program state
query (OSC 7501) when the session starts, so Claude reports its state on the terminal. When
Claude reports `idle` after `working` or `blocked`, the bridge ends the same turn its own
interrupt would end, with `turn_stopped` `status: "interrupted"`. In Claude 2.1.326 a turn that
ended otherwise reported no `idle` before the next prompt: it reported `done` with `Stop`,
`error` with `StopFailure`, `blocked` with `StopFailure` for a login refusal, and `working` after
an approval decision or an answered question. Esc and Ctrl+C typed in the canvas terminal window count as input, so
after that turn the input line is dirty unless a boundary consumed them (see
[Session observations](#session-observations)): health reports `waiting` with
`input_line_dirty`, and a turn from another actor waits for the user's next submission even if Esc left the line empty. In Claude
2.1.326, a turn interrupted before any of its answer arrived puts its prompt back on the input
line; after that, the line is empty, and a new prompt must be sent before the next turn runs.
Two interrupts still leave the turn open until Force Pause, a `control` `interrupt`, or the
`Stop` of the next prompt submitted from the terminal ends it: one typed after a prompt is
submitted from the terminal and before the bridge reads its `UserPromptSubmit`, and any
interrupt in a session hosted by a bound terminal program, where Claude's query goes to that
program. Force Pause also interrupts an opening that waits for a harness binding; after Resume
the actor opens the session again.

With no active turn, a prompt typed in the bound terminal program after an SDK `keys`
submission opens a turn with that batch's arrival index as its `cause`.
A later submission from the canvas terminal window clears that cause.
Without a key cause, the bound terminal's prompt emits `turn_started` and answers on `result`
only while window input remains unconsumed. Even Esc, Ctrl+C, an arrow key or Enter on an empty
line counts. With neither a key cause nor unconsumed window input, an open session folds the
submission as a harness-initiated turn on `record`, and a session that is not open records it
as a rejected input with reason `input_out_of_domain`.

### Ports

| Direction | Name | Value |
| --- | --- | --- |
| Inlet | `turn` **(primary)** | Prompt as `String` or UTF-8 `Bytes`, or a structured `Array` or `Object` (serialized to JSON text). Bare scalars (`Null`, `Bool`, `Int`, `UInt`, `Float`) are answered on `result` with an `input_out_of_domain` Err whose body is the input. |
| Inlet | `keys` | Present on `pty` transport (injectable via request mount, not a wire port). Accepts a `Bytes` batch for a PTY session. A request mount exposes both `inject` and `typeKeys`. |
| Inlet | `control` | An object with one of the operations below. It remains receptive while a turn runs. |
| Inlet | `tool_result` | Present when `tools` is non-empty. An Ok or Err envelope whose `call` matches a pending call: Ok carries `{ call, effect, value }`; Err carries `{ call, effect? }`. A session can have several calls pending; a per-turn invocation has at most one. See [tool_executor](tool_executor.md). |
| Outlet | `result` **(primary)** | Final output: `String` for default `result: "text"`, `Bytes` for `result: "bytes"`, or one parsed value for `result: "json"` (with or without `result_schema`). |
| Outlet | `record` | Labelled **Events** on the canvas. Open objects for the session observations listed below. |
| Outlet | `tool_request` | Present when `tools` is non-empty. `{ id, tool, arguments }`: `id` and `arguments` are bytes, `tool` is a string. Session arguments contain JSON text. |

Mount `keys` to send key batches without an auxiliary input actor or wire:

```ts
worker.in.keys.mount("terminal-keys", "request");
```

Here `worker` is an authored agent. On a connected SDK session,
`session.interactions.inject({ mount: { scope: [], local: "terminal-keys" }, payload: bytes, idempotency: key })`
sends a `Uint8Array` batch to that mount. Use a nonempty byte key for each new batch;
resending the same batch with the same key is a retry. Each batch is
recorded as the agent's own `keys` arrival with an external injection origin before it
is consumed. Direct injection does not pass through inlet holding. Wire deliveries
and direct injections use the same key handling and submission boundaries. Replay
reads these arrivals without writing the bytes to the PTY again. Other agent inlets,
including `turn`, do not accept request mounts.

The canvas terminal window calls `session.interactions.typeKeys({ mount, payload: bytes })`.
An agent using the SDK can make the same call. Both `inject` and `typeKeys` require
the Operator role and a request mount on the receiving agent's `keys` inlet.
`typeKeys` writes the bytes to that agent's terminal without recording a `keys` arrival.
For Codex, send Enter in its own batch after the text because Codex treats text and Enter in one batch as a paste.
In Codex 0.171.0 on macOS, Enter stayed in the input box when sent in its own batch immediately after the text.
Codex did not submit the prompt.
When Enter was sent one second after the text, Codex submitted the prompt.

An Operator can set the PTY grid with `session.interactions.resizeTerminal({ actor, cols, rows })`.
The `actor` address is the same `{ scope, local }` used in the `agent.signal` subscription's `args`.
This request needs no request mount.
The canvas terminal window sends its measured grid when its screen subscription opens.
It sends another request when its column or row count changes.
The request is not recorded.
Pause closes `typeKeys` input.
The actor still accepts resize requests during Pause.

`Accepted` means the session effect holds the resulting grid.
A pipe transport or an actor without a session effect returns `InputNotAccepted`.
An actor that is shutting down returns `EndedBeforeAnswering`.
The daemon returns `Unresolved` when the actor is not standing.
The wire body requires nonnegative integers for `cols` and `rows`.
The daemon rejects a body with invalid, missing or extra fields with `MalformedPayload`.

Subscribe to `agent.signal` with `args: { scope: [], local: "agent" }` to read that
agent's PTY screen (use the actor's own scope and local name). The session effect
parses terminal output even while no subscriber is attached. The first `Signal`
frame paints its current screen; later frames carry the difference from the last
screen handed to that subscriber. Reopening the subscription starts with the
current screen again. A subscriber without credit keeps one pending fragment in
the effect; further output replaces it with the difference to the current screen.

Each frame has origin `Live` and payload `{ rows, cols, bytes }`. The SDK reads
`rows` and `cols` as integers (`bigint`) and `bytes` as a `Uint8Array`. Resize the
receiving terminal to `cols` columns and `rows` rows before applying the bytes.
These are bytes rendered from terminal state, including terminal attributes and
input modes; incomplete escape sequences and UTF-8 stay in the effect's parser.
The fragments are not journal records. Opening `agent.signal` under a replay lens
is refused; replay does not open a PTY or reconstruct a past screen.

The actor's `presentation.size` sets only the window's box.
A new PTY session effect starts with 80 columns by 24 rows.
The last `resizeTerminal` request the effect receives from a canvas terminal window or an SDK caller sets its grid.
The effect clamps the grid to 20–500 columns and 5–200 rows.
The next fragment shows the applied grid.
Each fragment carries the grid that produced its bytes.
Changing the grid updates the active PTY and parser without reopening the session.
The next fragment redraws the whole screen using the new grid.
When the same effect reopens the session, it uses its last grid.
The grid is not recorded.
A daemon restart discards it.

A hidden runtime inlet, `session`, receives recorded harness-event arrivals. It is not a
public port and cannot be wired.

A PTY session holds `turn` while it waits for `session_opened`, a turn is running, or
input from a `keys` batch or the terminal window remains after startup, a submission, or a
terminal answer to a question the harness asked. A pending `keys` write also holds `turn`
until its outcome arrives. `keys` remains receptive. PTY sessions report health
`waiting` with reason `hook_channel_pending` while opening without a previous session end
and while the incarnation is not closing, until `session_opened` arrives or that opening settles. An opening after a session end keeps `session_refused` or
`session_ended` until `session_opened`, or until its own settlement leaves the new end. A restart
or Force Pause is not a session end: its reopening reports `hook_channel_pending` unless the
interrupted opening already followed a session end. A dirty input line with no running turn
reports `input_line_dirty`, a question the harness asked during a running turn reports
`question_pending`, and an unanswered edit has lower priority and reports `edit_pending`. `hook_channel_pending` does not distinguish a relay failure from an initial wait. `Stop`
ends the turn without clearing keys typed during it.

After the window sends keys to the session, there is a short interval before the agent
processes the bridge's `input_line` event. A turn admitted from another actor in that
interval appends its text to the user's draft. The session submits one prompt and
records the combined text in `prompt_submitted.prompt`.

| `control` value | Meaning |
| --- | --- |
| `{ "op": "interrupt" }` | Request interruption of the current turn. |
| `{ "op": "steer", "text": "..." }` | Add text to the current turn. |
| `{ "op": "answer", "request": "...", "answers": { "question-id": ["answer"] } }` | Answer the pending question of a `pipe` session; each question id maps to a list of strings. |
| `{ "op": "decide", "gate": 12, "request": "...", "allow": false, "reason": "...", "budget_ms": 1000 }` | Decide a pending permission with `approval: "control"`. `reason` and `budget_ms` are optional. Copy `gate` and `request` from the permission record. |

The actor records the `control` as a rejected input with reason `input_out_of_domain` if it has extra fields, invalid field types or another `op`. With no active turn, the actor also records an `interrupt`, `steer` or `answer` control as a rejected input with reason `input_out_of_domain`. While an accepted turn is still waiting for its session to open, `interrupt`
settles that input locally as interrupted; `steer` and `answer` are recorded the same way. An
`answer` whose `request` is not the pending question, and any `answer` in a PTY session, is
recorded the same way. On pi with `transport: "pipe"`, each turn is a separate process and every `control` is recorded the same way.

### Session observations

Bridge events below enter the actor as recorded arrivals. The outlet column describes
what the actor emits; the arrival and its outlet projection are separate observations.
The bridge reports changes in window input on the `session` inlet. The agent combines
those changes with its recorded `keys` batches to decide whether its input line is dirty.

| Event `kind` | Fields besides `kind` | Outlet projection |
| --- | --- | --- |
| `session_opened` | `session` | Stores the opaque session identifier without emitting on an outlet. The field can be `null` when the harness announces its ID with its first hook, as on a fresh Codex terminal. |
| `session_started` | `session`, `keys_through` | Folds the key boundary consumed by startup without opening a turn, then emits `record`. On Codex this comes from `SessionStart` with the first prompt. On pi it comes from `session_start`. |
| `prompt_submitted` | `session`, `prompt`, `cause`, `ref`, `keys_through` | Folds the consumed key boundary. When a terminal submission opens a turn, `turn_started.cause` on `record` is the submitting `keys` batch's arrival index. If the turn opens on window input with no key cause, it is the `prompt_submitted` arrival index. A wire submission matches its existing turn by `ref` and emits the event on `record`. A harness-initiated submission opens its turn and emits the event on `record`. |
| `turn_stopped` | `session`, `text`; optional `status`, `reason` | Ends the active turn through `turn_completed` with the same `status` and `reason`, without changing the input line; `status` and `reason` have the value space of those `turn_completed` fields. Without `status` the turn completed. In Claude PTY sessions, `Stop` supplies `last_assistant_message` as `text`, and `failed` comes from Claude's `StopFailure` hook, which runs instead of `Stop` when an API error ends the turn; `text` is its `last_assistant_message` (the error text) or empty, and `reason` is the code the harness adapter declares for the hook's `error` (`authentication_required` or `request_limited` in Claude's declaration), absent for an undeclared error. `interrupted` comes from an interrupt of an open turn or of a written turn whose `UserPromptSubmit` has not arrived, with empty `text`: the bridge's own, or one Claude reports as `idle` after `working` or `blocked`. A `UserPromptSubmit`, `Stop` or `StopFailure` of that turn that comes after the interrupt is recorded as `progress` with part `unsupported` and the hook's name as `text`. On Codex PTY, program state `error` ends a failed turn without a `Stop` hook. The session first records `progress` with part `unsupported` and text `harness_refused`. Its `turn_stopped` has status `failed`, empty `text` and no `reason`. The actor reports `turn_completed` with status `failed`. A late turn-end hook is recorded as `progress` with part `unsupported`. |
| `notification` | `reason`; optional `cause`, `session`, `observations` | `record`. From a PTY hook, `reason` is the hook's `notification_type`. Reopening before the first session ID arrives records `continuation_unavailable` with `cause: "session_unannounced"` and no `session`. A Codex terminal records `hooks_trusted` when Circular writes trust hashes, with `cause: "trust_replaced"` if a hash changed. If the trust check or write fails, it records `hooks_trust_skipped` with the cause described under [Harness binding and home](#harness-binding-and-home). The session also records its own: `rebound` when a turn restarts the harness on a changed binding; `continuation_unavailable`, with `cause: "resume_refused"` and `session`, when the conversation could not be resumed after a pool account change; `no_available_account`, with `observations`, when no account in the pool is available; `transport_terminal`, with `cause: "close"`, when an explicit close ended the transport; an effect failure spelling, with `cause: "current"`, when an agent with Edit could not write `current.ts` (see [Editing its scope](#editing-its-scope)); in a Claude PTY session in a `user` home, `folder_trusted` when Circular recorded the node folder as trusted in the user's Claude configuration, or `folder_trust_skipped` with `cause` `file_missing`, `file_unexpected`, `file_changed` or `file_unusable` when it left that file as it was (see [Harness binding and home](#harness-binding-and-home)); and, before a `session_ended` with the same reason, `account_removed`, a pool preparation code (`account_home_unavailable`, `account_session_path_conflict`) or a working folder code (`working_folder_missing`, `working_folder_not_directory`, `working_folder_protected`). A PTY session also records, without `cause`, `transport_terminal` when a hook connection closed before sending its body or the status relay's reply could not be written, and `interpreter_fault` when such a hook connection was reset or broken or the relay's socket could not be prepared for the reply. |
| `account_selected` | `account`, `reason` | `record`. The session chose `account` from the binding's pool; `reason` is `initial`, the previous account's blocking status (`quota_exhausted` or `authentication_required`), `policy` when the pool's rotation chose another account, or `account_removed`. |
| `turn_started` | `turn`, `ref` | Associates the harness turn id with the actor's turn; no direct outlet emission. |
| `progress` | `turn`, `part`, `text`; optional `item`, `phase`, `elapsed_ms`, `keys_through` | `record`. A `keys_through` folds the key boundary consumed by a terminal answer to a harness question. |
| `tool_call` | `turn`, `request`, `tool`, `arguments` (JSON text) | An allowed call emits `tool_request`; a disallowed name receives a failure reply with the `domain_rejected` processing cause in the harness. A call whose `request` is already pending receives a failure reply with the `input_out_of_domain` processing cause; other calls are taken at once. |
| `permission` | `turn`, `request`, `action`, `summary`, `detail`; optional `item` | `record`; with `approval: "control"`, the actor adds `gate`. |
| `question` | `turn`, `request`, `questions` (text) | `record`. Health is `waiting` with `question_pending` from this arrival until the question is answered or the turn ends. In a `pipe` session a `control` `answer` for this `request` answers it, and `questions` is the harness's question list as JSON text: from `AskUserQuestion` for Claude and from `requestUserInput` for Codex. In a Claude PTY session it comes from the `PreToolUse` hook of `AskUserQuestion` or `ExitPlanMode`, `request` is the hook's `tool_use_id`, and that tool's end (`progress` with phase `end` and that `item`) also clears it. `questions` is the question list as JSON text for `AskUserQuestion`, and the whole tool input as JSON text (which holds the plan) for `ExitPlanMode`. Answer in Claude's terminal prompt. A PTY session records a `control` `answer` as a rejected input with reason `input_out_of_domain`. |
| `turn_completed` | `turn`, `ref`, `status`, `text`; optional `reason`, and either `edit_program` or `edit_capture` | `result` for `completed` (or an `input_out_of_domain` Err on `result` when JSON result decoding cannot read the text), a `harness_refused` Err, or the code its harness adapter declares for that refusal (`authentication_required`, `quota_exhausted` or `request_limited`), on `result` for `failed`, `record` for `interrupted`. A harness-initiated turn emits this event on `record` for every status. A locally interrupted turn may have `turn: null`. |
| `session_ended` | `reason` | No direct outlet emission. The session outcome settles any remaining turn and reports effect failures. Unless the incarnation is closing, that outcome leaves health `waiting` with `session_refused` for `harness_refused`, or `session_ended` otherwise, until the next `session_opened`. An unanswered edit reports `edit_pending` after these session reasons clear. |
| `resume_refused` | `session` | `record`, and clears the old identifier. |
| `input_line` | `dirty` (Bool) | The bridge sends this event to `session` only when window input changes from clear to dirty or back. Mouse movement, scrolling and focus reports from the window leave the line unchanged and are not recorded. |

The agent emits `{ kind: "input_line", dirty }` on `record` only when the combined
line changes between clear and dirty. It starts clear (`false`) with no emission.
Unconsumed window input, unconsumed `keys` batches and `keys` writes awaiting a receipt
each count as dirty.
Mouse reports sent through SDK `inject` are recorded in the `keys` batch and count as input.
An `input_line` record follows any other records emitted for the same input. Clearing
the input state as a session closes also emits `dirty: false` when that condition
changes. Pipe sessions receive no window `input_line` events on the `session` inlet.

The PTY owner captures submission provenance when it accepts the hook connection,
before reading the hook body. For a submission from a recorded `keys` batch, `cause`
is the arrival index of the last written batch containing the adapter's submit key.
A window submission has `cause: null`, even after an SDK submission. Both have `ref: null`.
With no active turn and both fields null, the agent opens a turn with `turn_started` and answers
on `result` if window input remains unconsumed; if the window input is clear, an open session
opens a turn whose `prompt_submitted` and completion go to `record`, and a session that is not
open rejects the submission with `input_out_of_domain`.
`keys_through` is the last recorded batch wholly consumed by that submission, or `null`.
A submit batch with trailing bytes is not wholly consumed; later batches also
remain on the input line. Write receipts and hook arrivals fold this same boundary
in either arrival order. For a wire submission, `ref` identifies the turn admitted
from `turn`, `cause` is `null`, and subsequent human keys do not change its provenance.

For `session_started`, `keys_through` is the last wholly written key batch when the
hook connection was accepted, or `null` if none was written. These can include keys that answered startup dialogs.
On Codex this boundary comes with the first prompt. The actor folds them as consumed
without opening a turn. Keys written after that boundary still dirty the input line
and hold incoming `turn` prompts.

A question Claude asks in its own terminal during a turn also ends at a key boundary, but
only when the input line was clear as the question was asked. `AskUserQuestion` and
`ExitPlanMode` ask from `PreToolUse` to `PostToolUse`; the `progress` with phase `end` from
that `PostToolUse` carries `keys_through`, the last wholly written key batch when the hook
connection was accepted. An approval prompt that closes without a Circular decision ends
with a `control_cancel_request` progress (see below). The whole batch counts, including bytes written after the answer. Text written
before the question stays on the line.

While the session is open, no turn runs and the input line is dirty, health reports
`waiting` with `input_line_dirty`, since the `input_line` record that made it dirty; edit
replies wait with the other `turn` inputs. Keys written during a turn do not report it
until that turn ends. Keys outside a question asked on a clear line are not consumed by any
boundary: after that turn the line stays dirty and reports `input_line_dirty` until a
prompt is submitted from the terminal. These include text typed before a question, keys
typed in an approval prompt before a Circular decision answers it, local commands, and Esc
or Ctrl+C outside a question. If the tool handling a question fails, the question ends without consuming a key batch. Esc
inside a selection question also leaves no boundary: it interrupts the turn, which the bridge
ends as `interrupted` when Claude reports `idle`, and the line stays dirty. Esc or No in an
approval prompt reaches a boundary: when Claude stops that turn and reports `idle`, the bridge
ends it as `interrupted`, and a line that was clear when the prompt was asked is clear again. A
turn that stays open (see [Session lifetime and turns](#session-lifetime-and-turns)) ends by
Force Pause or a `control` `interrupt` as `interrupted`. While a turn stays open, a prompt
submitted from the terminal does not open a turn: its `Stop` completes the open turn, and its
answer becomes that turn's result.

`progress.part` accepts `message`, `plan`, `command`, `file_change`, `reasoning`, `tool`
and `unsupported`. The bridges use `unsupported` to report requests or signals they cannot
associate or handle; its `text` is the harness's own name for that frame. Text deltas and
complete-item observations can both appear; `record` is not a final-answer concatenation
format. `phase` is `start` or `end` for command, file-change or tool items. `elapsed_ms`,
when present on an end event, is a bridge-measured duration recorded as data, not a Circular
clock.

`permission.action` is `command`, `file_change`, `permissions` or `tool`. Permission
records describe requests the harness actually makes. Claude's declaration asks before every
Bash command, including read-only ones it would otherwise run unasked. On pipe, Codex's declared approval
policy is `untrusted`; it does not ask about every trusted command. An unasked action has no
permission gate in this stream. Boundary-denial records are also emitted on `record` when the session's
outcome carries them.

A commit for a Codex agent with `transport: "pty"` and `approval: "required"` or `"control"` fails before the session opens with code 37 (`config.approval is not supported by transport pty`).
Omitting `transport` selects the default `pty` and adds `(omitted, default)` to the same rejection.
On macOS, Codex 0.171.0 ran the command without a decision when the `PreToolUse` hook timed out or its process exited.
Use `transport: "pipe"` for Codex commands that need approval.

On the Codex terminal, the declaration maps `Bash` to `command` and `apply_patch` to `file_change`.
With `approval: "none"`, each request in the declaration's table produces a `permission` record keyed by the hook's `tool_use_id`.
Circular replies without a decision, so the tool runs without an approval prompt.
Tools outside the declaration's table run without a permission request, including Circular's tools.
Circular tool calls reach the hook as `mcp__circular__<tool name>` because the declaration passes the `circular` MCP server with tool approval `approve`.

On pipe, agy and opencode send permission requests through ACP's `session/request_permission`.
On PTY, agy's `PreToolUse` hook asks Circular about `run_command`, `write_to_file`,
`edit_file`, `create_file` and `delete_file`. Other tools follow agy's own policy.
On both transports, opencode's `OPENCODE_PERMISSION` setting makes `bash` and `edit` ask.
On PTY, the node folder's plugin forwards `permission.asked`. Choosing **Deny** ends
the opencode PTY turn with status `failed`.

In a Claude PTY session the permission comes from the `PermissionRequest` hook, and the decision
returns to that waiting hook. While the hook waits, the terminal also shows Claude's own
prompt, and the first answer decides. The hook waits at most `process.deadline_secs`; at
expiry Claude denies the call. When the waiting hook ends without a Circular decision (expiry,
Esc in the terminal, or an answer in the terminal), the request is withdrawn: a `progress`
record with part `unsupported` and text `control_cancel_request` is emitted, as in the
stream-json session, and a later decision for it is refused. If the input line was clear
when the request was asked, that record carries `keys_through`, the last wholly written key
batch when the hook ended. A request Circular decides emits no such record. With
`approval: "required"`, a withdrawn request's allow effect stays in the agent’s pending requests, and health stays
`waiting` without a reason, until a person decides that entry or Force Pause ends it.

In a Claude PTY session, `AskUserQuestion` and `ExitPlanMode` requests are not permission records and
do not pass the `approval` policy. Their answer exists only in Claude's own prompt. Their
`PreToolUse` hook emits a `question` record after its `progress` start, and health reports
`waiting` with `question_pending` until that tool's `PostToolUse` or the end of the turn. The
session answers their `PermissionRequest` hook without a decision, emits a `progress` record
with part `unsupported` and text `PermissionRequest`, and Claude's prompt in the terminal takes
the user's answer. Esc inside such a question interrupts the turn without a `Stop` hook; the
bridge ends that turn as `interrupted` when Claude reports `idle`, which ends the question and
its `question_pending`.

### Configuration and approval

| Key | Values | Meaning |
| --- | --- | --- |
| `harness` | Declared harness name; required | The external harness to run. Its executable and harness settings come from the state's binding. |
| `result` | `"text"`, `"bytes"` or `"json"`; default `"text"` | Selects the type of the result outlet: UTF-8 string (`"text"`), raw bytes (`"bytes"`), or one strict JSON value (`"json"`). |
| `result_schema` | Optional object | Claude and Codex enforce this JSON Schema on pipe with `result: "json"`. agy and opencode reject the key on both transports (code 37). Codex and pi reject this key on PTY (code 37). Pi accepts it with JSON results on pipe. Its per-turn process receives no schema. Omission supplies no schema. An explicit `{}` supplies an empty schema. |
| `tools` | Optional array of objects, default `[]` | Allowed Circular tools; declares the `tool_request` and `tool_result` ports when non-empty. On PTY, Codex and opencode accept the list. Claude, agy and pi reject a non-empty list (code 37) unless you select pipe. Omitting `tools` declares no Circular tools. |
| `transport` | `"pipe"` or `"pty"`; optional | Uses the harness default, or pipe if none is set. A transport the harness does not declare is rejected with code 36. If `transport` is a reference, judgments that read it wait for its value. Code 37 names the unsupported key, including `terminal` on pipe, `result_schema` on PTY, or `working_folder` on a transport the harness does not declare for it. |
| `approval` | `"none"`, `"required"` or `"control"`; default `"none"` | Whether the harness step needs approval. For Codex, use `transport: "pipe"` with `"required"` or `"control"` because PTY rejects both with code 37. |
| `terminal` | String, default `"tty"` | Terminal for PTY sessions. Use tty or the name of a terminal binding. |
| `instructions` | Optional string | Text the harness receives when a session opens. Omission leaves the agent without an instructions file. An empty string supplies empty file contents. |
| `model` | Optional string or outlet reference | The harness receives the model name as written. Omit it to use the harness default. Claude uses `--model <name>` and Codex uses `-c model=<name>` on both transports. agy and opencode use ACP's `session/set_model` on pipe and `--model` on PTY. For opencode, use `provider/model`. Pi uses `--model <name>` on PTY and rejects `model` on pipe (code 1). The daemon rejects this field at commit on harnesses without a `[model]` declaration. Changing the model starts a new incarnation. New turns go to its session. The harness decides which names it accepts. A refusal during opening is recorded as `session_ended`. A refusal during a turn is recorded as a failed turn. |
| `working_folder` | Optional string | Absolute path to the folder the harness starts in and can write to. Only Claude PTY accepts this key. Codex and pi reject it on both transports (code 37). On omission, the harness starts in the agent's node folder. |
| `capabilities.Edit.approval` | `"none"` or `"required"`; no default | Declares Edit for the whole scope containing this agent, excluding parent scopes. With `"required"`, each edit that passes its checks waits for human approval. With `"none"`, only edits that widen rights need approval. This policy is separate from the turn's `approval` above. Omit Edit to withhold this permission. Pi accepts Edit on PTY. Its pipe transport rejects Edit at `capabilities.Edit` (code 1). See [Editing its scope](#editing-its-scope). |

When agy or opencode opens a pipe session, a model outside the harness's list fails opening.
Before starting either TUI, Circular creates or loads the session through ACP and checks the
configured model with `session/set_model`. An unknown model fails opening with `harness_refused`
for both new and resumed sessions.
On pi 0.83.0, a model name pi did not recognize ended the terminal opening with `session_ended` and reason `transport_terminal`.
The actor reported `waiting` with `session_ended`.
With pi 0.83.0 signed in to ChatGPT on macOS, `gpt-5.6-terra` without a provider prefix resolved to a different provider that had no key.
Pi showed `No API key found` in the terminal.
The turn stayed open with no `turn_stopped`.
On pi, specify the model as `<provider>/<model>`.

Use `result: "json", result_schema: { ... }` on Claude or Codex pipe to request a schema. Circular checks that
`result_schema` is an object, passes it to the harness and does not validate its contents.
In testing, Codex rejected schemas unless every object listed all its properties in `required` and set `additionalProperties: false`. A harness rejection is
recorded as a failed turn. JSON decoding remains strict, including when no schema is supplied.

A tool entry has a `name` string and optional `description` string and `input_schema`
object. On pipe, agy and opencode receive the Circular tool server through ACP's `mcpServers`
in `session/new` or `session/load`. On PTY, opencode reads the `mcp` entry in `opencode.json` in
the node folder. An agy PTY takes no Circular tools. The pi terminal declaration passes no MCP server. An empty array permits
no Circular tool names. With a per-turn harness, a request for a name outside the policy, or
a tool reply whose failure cannot be carried by the invocation result type, ends the turn
with Err on `agent.result`. A name outside the policy uses `domain_rejected`; an executor
rejection retains its original reason. An effect failure with a known effect is returned
to the invocation harness as that tool result. Entries without a string `name` are rejected at config admission.
The shared reader rejects non-object entries, invalid names, non-string descriptions and
non-object schemas. Although the catalog slot is `Any`, `tools: ["echo"]` does not pass
creation admission. There is no `fallback` key.

| `approval` | Session harnesses | Per-turn harnesses |
| --- | --- | --- |
| `none` | Emit each permission on `record` and reply without waiting for approval. | Submit the invocation without an approval request. |
| `required` | Hold the permission’s allow reply for a decision. Press the agent’s name in its scope to see its requests. Approval sends allow; rejection causes a deny response. Opening and turn submission do not ask for approval. | Require approval for the `AgentInvoke` invocation. |
| `control` | Emit a permission with `gate` and await `control` `decide`. | Accepted as config, but there is no session permission stream or control handling; it does not gate the invocation. |

The Codex terminal accepts only `none` (code 37 for the other values).

These replies apply to individual requests. They do not grant session-wide approval or
replace a downstream tool actor's approval policy. Circular retains the OS process boundary.
In a PTY session, Claude's `AskUserQuestion` and `ExitPlanMode` requests do not pass this
policy; the user answers them in the terminal (see [Session observations](#session-observations)).

Session harnesses consume each matching tool reply once. At the harness boundary,
Ok becomes `{ ok: true, value: <success value> }` and Err becomes
`{ ok: false, value: <reason object> }`. Claude receives the value with `isError`;
On pipe, Codex receives it in `contentItems` with `success`. A session can have several calls
pending at once; each reply answers the harness request named by its `call`. A reply whose
`call` is not pending leaves the pending calls intact. The session turn waits for the
model's subsequent progress.
The harness receives a top-level String or valid UTF-8 Bytes as its text, and other
values as JSON text. Within that JSON, valid UTF-8 Bytes at any depth become strings;
non-UTF-8 Bytes become arrays of byte numbers. JSON documents inside UTF-8 Bytes remain
string content. Values on ports and in the journal retain their Bytes representation.

### Editing its scope

An agent with `capabilities.Edit` and a session harness edits through its node folder.
When a session opens, the engine runs the installed SDK to write `EDITING.md` in the node
folder. That file names the node folder by its absolute path, lists the reply fields and
rejection codes and names the installed public instructions. If it cannot be written, the
session does not open. The harness
does not read `EDITING.md` by itself, so the agent's `instructions` should tell it to read
`{node_folder}/EDITING.md` before editing.
Pi takes no `instructions` and its terminal session disables context-file discovery
(`--no-context-files`), so point it to `{node_folder}/EDITING.md` in the turn text.

During a turn, the harness writes an SDK change program to `edit.ts` in the node folder. At
the end of that turn the engine captures it as `edits/<name>.ts`. The turn-end event records
the captured name in `edit_program`, or a capture failure code in `edit_capture`. The program
is evaluated with the installed SDK inside the session's process boundary, and the resulting
edit goes to the edit actor. Pi accepts `capabilities.Edit` for a terminal session.
On pi with `transport: "pipe"`, the commit is refused with `ConfigRejected` (code 1) at `capabilities.Edit`.
A reference to `capabilities`,
`capabilities.Edit` or `capabilities.Edit.approval` is refused at commit with `ConfigRejected`
(code 1) at that slot.

The engine also writes the current program for the agent's scope to `current.ts` in the node folder. It uses the same SDK function that writes `current.ts` for a `circular edit` session. It holds that scope's actors, wires, mounts, labels, positions, views and notes;
with templates or container scopes it is a `current/` folder of modules. It is written when the
session opens and before each turn the session delivers reaches the harness, and that turn waits
for the write. A prompt typed in the harness's own PTY terminal waits at its hook until a write
that started after it ends, and then its turn starts; with no Edit it starts at once. A write
failure releases it too. While the actor is paused, the first typed prompt still starts after the
write, and a later one waits at its hook until Resume or the hook deadline. Changing `current.ts` has no effect on the pipeline. `edit.ts` is the entry point for edits. If the current program cannot be written, the session records a `notification`
with `cause: "current"`. Its `reason` is `edit_program` if the evaluator saved `current.diagnostics.json` or
`interpreter_fault` if it could not save the file. After a failed read or reconstruction, the SDK tries to remove
the current copy. If the writer stops early, for example on Force pause, both files stay
as they stood when it stopped. An agent without `capabilities.Edit` gets neither `EDITING.md` nor
`current.ts`. For an agent inside a `pipeline_actor` scope, `current.ts` covers that scope and its descendants. Names are relative to the agent's scope. The parent scope is excluded. That scope's boundaries are written as `input(...)` and
`<actor>.output(...)`.

The engine captures only `edit.ts` in the node folder. Its child modules go beside it in the
node folder, as `current/` holds them: a `pipelineActor` `source` names `scopes/<name>.ts`,
and a template function is imported from `./templates/<name>.ts`. The evaluator reads the
program from the node folder when the evaluation starts, after the turn-end event: the captured
entry, the files it imports and every `.ts` file under `scopes/`. Each `scopes/` and
`templates/` module it reads is copied to `edits/<name>/` beside the captured program and
removed from the node folder if it still holds the contents read, whatever the result, so a
module does not join the next edit; a diagnostic that names such a module refers to that copy.
Nothing reads the copies back. When the program cannot be read, the edit ends as `failed` with
`edit_program` and its modules stay in the node folder. With `working_folder`, the harness
starts in the working folder. In `instructions`, use `{node_folder}/EDITING.md` for the
editing guide, `{node_folder}/current.ts` for a single-module program and
`{node_folder}/edit.ts` for changes. An `edit.ts` written outside the node folder is not captured: the
turn-end event records neither `edit_program` nor `edit_capture`, and no reply follows.

An agent inside a `pipeline_actor` scope edits the scope it stands in and the scopes below
it. The installed SDK evaluates `edit.ts` in that scope. There, `circular:current` names the existing actors, and the program declares new actors in the same scope. A name from the parent
scope is not in `circular:current`; importing one ends the edit as `failed` with
`edit_program`, and the diagnostic is `authoring.current.lookup-missing`.

Templates are edited at the root. For an agent inside a container, the outcome depends on
what its program asks the daemon to do.

- If a call in the template body requests `actor.create-admission` (for example,
  `projectInput({ topic })`), evaluation ends with `failed` and `edit_program`. The
  `Admission` diagnostic has code 8 and points to the call. Its message names the
  requested root scope and the subtree the agent's hand can read.
- A standalone template whose body needs no create-admission read (such as an empty
  function) reaches the edit. The daemon returns `rejected` with code 8. The reply's `at.command`
  identifies the template write. The message names the root scope it would write to and
  the subtree the hand can edit.
- Declaring that empty template and placing a container bound to it in the same edit
  requests candidate admission in the container agent's scope. The daemon requires a root
  edit for the template. Evaluation ends with `failed` and `edit_program`, with an
  `Admission` diagnostic (code 1) at the template command and its source location.

If a declaration would be rejected in a person's edit, the daemon rejects it for the same reason before approval.
An agent declared by a template has no scope of its own to edit inside a template-bound
`pipeline_actor` or a `replicator` cell. If it declares `capabilities.Edit` with either approval
value, the daemon rejects the edit before approval with `ConfigRejected` (code 1) at
`capabilities.Edit`. This also applies when a later edit binds the stored template.

An edit widens rights if it declares, changes or moves an actor whose `capabilities` name a
right the editing agent lacks. This includes changes that keep the right or only change
what it allows. The check includes the body of each template the edit declares. It also includes a
stored template's body the first time the edit binds it.
An agent in the root scope starts with all capability rights (`FsRead`, `FsWrite`, `HttpFetch`,
`ProcessSpawn`, `UserNotify`, `NetworkListen`, and `Edit`), so placing or updating
`request`, `file`, `tool_executor`, `notify`, or `webhook` actors does not widen its rights.
An agent inside a container scope (`pipeline_actor`) holds only `Edit`, so placing actors with
capabilities it lacks widens rights.

An agent's edit can declare or change an agent in its scope with `capabilities.Edit`. The
receiving agent edits the scope it stands in. When the editing agent's Edit approval is
`"required"`, granting Edit with `"none"` widens rights. This includes granting it to a new
agent or changing approval from `"required"` to `"none"` for another agent or for itself.
Keeping an agent's existing `"none"` policy does not widen its Edit right.
The editing agent can move actors within its scope with `moveToScope(actors, target)` from
`@circular/core`. When its own approval is `"required"`, moving an agent with `"none"`
outside that agent's original scope and its descendants widens rights. A move to the same
scope or a descendant preserves the existing Edit right.

No part of the edit takes effect while approval is pending. A person can approve the same
rights they could grant directly, including rights the editing agent lacks. The edit stays
within the editing agent's scope. The daemon rejects writes outside it with
`RoleInsufficient` (code 8). If a person denies the edit, the daemon rejects it with `ApprovalDenied`
(code 46). After approval, the daemon rejects the edit with `RevisionConflict` (code 26) if
the revision no longer matches the expected one.
After approval, the daemon also rejects the edit with `RevisionConflict` (code 26) if the
declarations it would place differ from those shown for approval, for example because a stored
template it binds changed while approval was pending.

From the time the captured program is submitted for evaluation until the answer is folded, the
agent reports `waiting` with `edit_pending`, with either approval value. With `"required"`, an edit that
passes its checks waits for a person to approve or deny it. An edit that widens
rights and passes its checks also waits with `"none"`. Press the actor’s name in its scope to review the edit. The waiting request's
summary lists the actors the edit creates, updates and retires and the wires it connects and
disconnects. Its `declarations` lists every actor declaration the edit writes, and each actor
the edit moves under the name it moves to, with `name`,
`kind`, `config` as declared and `config_refs`, where a reference stays a reference. A moved
actor is listed with its declaration as it stood before the move, so a reference to an actor
that the same command moves is listed under that actor's old name. A
declaration in a template body carries that template's name in `template`; a body is listed
when the edit declares the template, or when a container in the edit binds a stored template.
A standing container that binds that template but is not in the edit is not listed. Retiring a
template, and the removal of actors a template minted, are not listed.

In `runtime.approvals`, `widenings` is `null` for an effect approval, `[2n, reason]` for an
unreadable Edit request or `[4n, rows]` with one row per right the edit widens (`[4n, []]` if none).
Each row gives the command number in `command`, the `actor` name, the `template` name
(`null` outside a template body), the `capability` name, its config path in `at`
(`capabilities.<name>` or `capabilities.Edit.approval` for policy rights) and its `range` (file roots,
program `targets` and `egress`, hosts the daemon allows, an Edit scope, or `null` for no range).
A range supplied by a config reference at activation is `[2n, 3n]` (`RangeFromConfigReference`).
A range the daemon could not read is `[2n, 2n]` (`EffectProjectionFailed`).
An Edit row's `approval_path` points to `capabilities.Edit.approval` only when the requesting
agent's Edit approval is `"required"` and is `null` otherwise.

With `"none"`, an edit that does not widen rights is accepted or rejected immediately after its checks.
The reply arrives as one JSON line in a later
turn input of the agent. It names the captured program; its fields are listed in `EDITING.md`.
Turns do not wait for the reply.

### Command gates and budgets

With `approval: "control"`, `gate` is the permission arrival's sequence number in **this
actor's** recorded arrivals. It is not reused across session reopening, edits or restart.
A provider may reuse `request`, so send back both values. If the pair is missing or does not match a pending request, the actor records the `decide` control as a rejected input with reason `input_out_of_domain`.

`reason` is optional text.
An empty string counts as no reason.
On pipe, the Codex decline response has no reason field.
Codex sends the decline, then sends the reason to the requesting turn with `turn/steer`.
With no reason, Codex sends no steer.
On pipe and in the terminal, Claude sends the reason in the denial's `message` field.
In agy and pi terminal sessions, the hook's denial carries the reason.
With no reason, Claude's denial message and these hook denials carry `"denied"`.

`budget_ms` is an optional nonnegative integer. To allow a command with a budget, the permission must have action `command` and an `item`. If an allowing `decide` sets a budget for another permission, the actor records the control as a rejected input with reason `input_out_of_domain`. The budget runs
from the later of that item's recorded command-start arrival and the allowing `decide`
arrival, using the actor's time effect.
Claude sessions and Codex pipe sessions report a command's start before asking, so the budget excludes time spent deciding.
Zero expires immediately once a start exists. A folded command end makes its
timers inert.
For a denial the actor does not arm a budget. Claude also sets an allowed Bash input's
`timeout` to the supplied budget.

If a budget expires before the command end is folded, the actor sends `interrupt` and emits
`{ kind: "over_budget", request, item, command, budget_ms }` on `record`. Multiple permissions
for an item keep separate budgets; the first expiry emits one interruption and one notice
for that item. The actor prefixes those notices to the next turn's text. The engine does
not estimate command duration.

### Failures and recovery state

A failed send that answers no turn (`keys`, `control`, `permission`, `answer`, `close` or
`tool_result`) is recorded as an effect failure on its settlement and answers nothing. Unless
the send was settled as `Interrupted` or its approval was rejected, progress the harness
reported before the failure still appears on `record`. A successful settlement of such a send
with the wrong outcome kind is recorded as an `input_out_of_domain` rejection. A failed turn
submission answers that turn on `result` with an Err carrying the failure's code, and a
submission settled with another outcome kind answers it with an `input_out_of_domain` Err; when
that turn has already ended, either settlement is recorded as `outcome_unclaimed` instead. A
turn submission settled as `Interrupted` is the exception: it answers nothing on `result` and
records no rejection, whether or not its turn has already ended. Restart settles unfinished
submissions this way, and so does a session that ends before the harness takes the turn. Both
settle those submissions after the session's own outcome, so the session's outcome settles a
turn that is still waiting. When Force Pause interrupts a submission Circular still holds, such
as one waiting for a binding, a turn still waiting for it is recorded as `turn_completed` with
`status: "interrupted"`.
A session that ends under a waiting turn settles that turn as described in
[Session lifetime and turns](#session-lifetime-and-turns). Rejected input records use reason `input_out_of_domain` and identify the original input for stale turn signals, a `control` with no active turn or session, an out-of-domain `control`, and a decision or answer for a request that is not pending. A one-shot invocation outcome that
arrives with no invocation in flight is recorded as `outcome_unclaimed`.
If a `result` Err reaches an inlet that does not accept a Result, such as a `tap` inlet, that inlet records it as a rejected input. An interrupted effect
on restart is folded as interruption; a rejected approval is answered with deny.
A rejected approval of a per-turn invocation fails it with `approval_denied`. A per-turn
invocation stopped by `process.deadline_secs` fails with `transport_terminal`.

State is reconstructed from recorded arrivals. Agent checkpoint schema 6 carries logical
state, including the recorded resume identifier, turn and timer counters, notices and any
accepted text still awaiting an opening. The hook does not checkpoint a submitted session
turn. It stores no external client, process or socket. Older cache schemas are rejected;
replay reconstructs the state.

### Custom harness declarations

At startup the daemon loads regular `<state>/harnesses/<name>.toml` files alongside its
built-in adapters. The TOML `name` must match the filename stem and use
`[a-z][a-z0-9_-]*`. The names `claude`, `codex`, `pi`, `agy`, `opencode`, `memory`,
`reference`, `pty` and `host` are reserved. A malformed declaration or name collision
reports the offending path at startup. Use `circular harness list --state "$STATE"`
to find the registered name and check its saved executable. The actor creation catalog lists
custom harnesses alongside built-in harnesses. When you select one, the daemon uses the
same registry to validate the edit at commit, grant capabilities and assemble the executor.

For a program that reads a prompt from standard input and writes its answer to standard
output, save this declaration as `harnesses/local-cli.toml` in the daemon's state directory.

```toml
name = "local-cli"

[invoke]
new = []
resume = []
prompt = "stdin"

[output]
format = "text"

[boundary]
```

Session adapters can use the built-in bridge protocols. In a hooks declaration,
`[session.pty.files]` maps each destination relative to the node folder to a UTF-8
template relative to `<state>/harnesses/<name>.d/`. The loader reads the listed files
at startup. Directories such as `harnesses/claude/` hold separate harness data.

### Harness binding and home

For a PTY agent, the `terminal` setting selects `tty` or a named terminal binding. To list, bind or unbind a terminal, see [Bind a terminal for a PTY agent](../../QUICKSTART.md#bind-a-terminal-for-a-pty-agent). The first bind needs `--declaration` and a TOML `name` matching the binding.

Bind an installed program with
`circular harness bind <name> --program <absolute-program-path> --state "$STATE"`.
Read the saved binding back with `circular harness list --state "$STATE"`, which reads
`daemon.harnesses` on a daemon session. The daemon holds one set of bindings for all its
pipelines. A pipeline's `agent.harnesses`, read on that pipeline's session, reports the binding
it holds and the outcome of applying the last saved request it received (`application`). The
application's `request` names that request's saved `program`, `settings` and `pool` (null without an
account pool), or is null for the binding the pipeline read when it opened. Right after a bind is
accepted it can still be an earlier request's, so compare `request.program`, `request.settings` and
`request.pool` with `saved`, `saved_settings` and `saved_pool` before reading it as that bind's
outcome. A null `request` means the binding read at opening, which until the pipeline receives the
bind can be the earlier one.
Without a binding, a session opening waits with health `waiting`, reason `harness_unbound`,
even before a first turn. An unexecutable bound program waits with `harness_unusable` and
detail code `agent_harness.program_not_executable`.

`agent.harness-candidates` returns one row per declared harness with `name`, `found`, `login`,
`transports`, `config_keys` and `settings`. `transports` lists the transports the harness accepts.
`config_keys` lists the harness-specific agent config keys its declaration accepts at commit. `settings`
lists its declared choice settings as `{name, default, choices: [{value, path}]}`. Each `path`
is the resolved path for that choice, or `null` when the choice has no path.

To refresh the search path, run `circular harness path --state "$STATE"` or call
`setAgentHarness(session, { harnessPath: { budgetMs } })` on the daemon session.
Discovery checks the declared candidates first, then the absolute directories in the saved
`[agent] harness_path`. The daemon passes that value as `PATH` to new harness processes for turns,
sessions and sign-in checks. `daemon.harnesses` reports it in `anchor.harness_path`.
See [Harness settings Circular may modify](../../DATA.md#5-harness-settings-circular-may-modify).

Bindings live in `<state>/config.toml`, under `[agent] harnesses`. Settings belong to the
harness. A pipeline's `agent.harnesses` reports `settings`
with defaults applied and `saved_settings` with only explicitly saved choices. Changing a
binding reaches an open session at its next turn: a running turn finishes on the old binding,
and the next turn restarts the harness process on the new binding, records a `notification` with
reason `rebound` (a pool account change records `account_selected` instead), and resumes the same
conversation, or records `resume_refused` and starts a new one when the new home does not have
it. A `transport: "pty"` session takes the new binding at its next opening. If Claude then
ends before its first `SessionStart` hook with `No conversation found with session ID` for the
identifier, the PTY session records `resume_refused` and starts a new conversation once. Per-turn invocations
take the new binding on their next invocation.

Both Codex and Claude declare `home`, with choices `user` and `circular` and current default
`user`. These paths are read from their declarations:

| Harness | `user` | `circular` |
| --- | --- | --- |
| `codex` | `~/.codex` | `<state>/harnesses/codex` |
| `claude` | `~/.claude` | `<state>/harnesses/claude` |

`user` passes no home variable to the harness: it finds its home and login as it does when
you run it yourself. Codex then reads that home's configuration, including MCP servers and
model settings. Claude's session arguments enable `--strict-mcp-config` and disable hooks, so
user MCP servers and hooks do not run. Claude's PTY arguments also enable `--strict-mcp-config`
and load no settings files (`--setting-sources ""`); only Circular's own hooks run. `circular` passes the state-directory path through
the harness's home variable (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`). A harness looks up its login
by that variable, so each harness needs one login in that home; Circular does not copy or
link credentials. Binding a `circular` home creates it with mode 0700 when it is missing, and
a turn creates it again if it is gone. Before a Claude
PTY session opens in a `circular` home, Circular records in that home's `.claude.json` that
onboarding is complete and that the folder the session starts in (the node folder, or the
actor's `working_folder`) is trusted. Before a Claude PTY session opens in a `user` home in
the node folder, Circular adds that folder's trust (`projects["<node folder>"].hasTrustDialogAccepted`)
to the user's `~/.claude.json`, keeps every other value and the file's mode, and records
`notification` `folder_trusted`. The rewritten file is indented by two spaces, and its keys
can come in a different order. It writes nothing when the file already trusts the folder. It
does not create the file and does not replace a link, and it leaves the file as it was when
another program replaced the file while Circular was writing. Then the session records
`folder_trust_skipped` with the `cause` (`file_missing`, `file_unexpected` for a file that is not
a JSON object or a link, `file_changed`, `file_unusable` for a file that could not be read or
written) and Claude shows its own prompts. A session that starts in a `working_folder` in a
`user` home shows Claude's trust prompt for that folder each time the session opens, because
the answer is not kept in `~/.claude.json`; answer it through `keys`. With either
choice, the boundary permits session data writes in the home and denies writes to the
declared configuration, instruction and extension paths.

Before a Codex terminal starts, Circular asks Codex's `app-server` for `hooks/list`.
For each of Circular's session-flag hooks that Codex reports as untrusted, Circular writes the hash
supplied by Codex to `trusted_hash` under `[hooks.state."<key>"]`.
It edits `~/.codex/config.toml` for `home: "user"` or `<state>/harnesses/codex/config.toml` for `home: "circular"`.
It preserves the other keys and replaces the file atomically.
If the file is missing, Circular creates it with only the trust entries and mode `0600`.
In a `user` home this requires an existing directory that is not a link.
When updating an existing user file, Circular preserves its permissions.
In a `circular` home it writes with mode `0600` and can replace a link after reading its target.
If Codex already trusts all of Circular's hooks, Circular writes nothing.

A write records a `notification` with reason `hooks_trusted`.
When a Circular key held a different hash, the notification includes `cause: "trust_replaced"`.
If you supplied a different session-flag hook under that key, Codex asks about it the next time you run it.
The hook command contains the daemon executable's path.
Starting Circular from a different executable path gives the hooks new hashes on the next opening.

If the trust check or write fails, the session records a `notification` with reason `hooks_trust_skipped`.
The `cause` identifies what happened.

- `file_missing` means the user home directory was missing.
- `file_unexpected` includes a non-regular file, invalid TOML, or a link at the user home or its config file.
- `file_changed` means the file changed during the write.
- `file_unusable` means Circular could not read or write the file.
- `harness_unanswered` means the query to Codex failed.

The terminal does not start.
The session records `session_ended` with reason `harness_refused`.
The actor reports `waiting` with `session_refused`.

If the selected home has another hook awaiting review, Codex shows **Hooks need review** in the terminal window before the session opens.
On the first opening, the actor reports `waiting` with `hook_channel_pending` while that screen is open.
Choosing **Continue without trusting** in the window opens the session with Circular's hooks active.
An unanswered review ends the opening at the daemon's process deadline.
The state's `config.toml` sets this under `[process]` with `deadline_secs` (default `1800` seconds).
The session records `session_ended` with reason `interpreter_fault`.
The actor then reports `waiting` with `session_ended`.

Select the home through the binding command:

```sh
circular harness bind codex --program /absolute/path/to/codex --state "$STATE" \
  --setting home=circular
circular harness list --state "$STATE"
```

The SDK spelling is `setAgentHarness(session, { name: "codex", program:
"/absolute/path/to/codex", settings: { home: "circular" } })`, imported from
`@circular/client`, on an established owner-local session with the Operator role.
Only declared settings and choices are accepted. `home` is not an actor config key.

For a `circular` home, log in once with that home variable and the installed CLI's login
command. These commands are run by the user, outside the pipeline:

```sh
CODEX_HOME="$STATE/harnesses/codex" /absolute/path/to/codex login
CLAUDE_CONFIG_DIR="$STATE/harnesses/claude" /absolute/path/to/claude auth login
```

An optional `[sign_in]` table in the harness declaration gives the login arguments in `args`,
a nonempty array of strings. The commands above use `args = ["login"]` and `args = ["auth", "login"]`
respectively. Login rows in `agent.harness-candidates` (`login`), `agent.harnesses`
(`login` and `saved_login`) and `daemon.harnesses` (`saved_login`) include `sign_in`.
It is a shell-quoted POSIX command for that row’s absolute program path and arguments, with
the home variable set when applicable. It is `null` if the declaration omits `[sign_in]`,
the program is missing or the daemon cannot resolve the session’s authentication home.

`circular doctor --state "$STATE"` and `circular harness list` ask the
daemon to check each login, with a budget of 5,000 ms from the request. The daemon runs the
check the harness declares with the bound or found program, once per login home and once per
account with an account pool, inside the same environment and boundary as a turn. Codex
declares `login status` and Claude declares `auth status`; a harness that declares no check
reads `check_not_declared`. Neither agy nor opencode declares a login check. agy uses the
macOS keychain and has no login status command. Some opencode models run without a login.
The check can write the harness's own files in that home, as a turn
can. The daemon creates no home for a check: a missing home reads `home_unavailable`, and the
check does not run. Each answer is `logged_in`, `not_logged_in` or `unknown` with a reason
code; the harness's output is not passed on.

### Example

After binding `claude`, this declaration queues permission requests and uses taps to expose progress and final output. Press the agent’s name to review its requests.

```ts
import { agent } from "@circular/core";

export const assistant = agent({
  harness: "claude",
  approval: "required",
});
export const progress = assistant.out.record.tap();
export const answer = assistant.out.result.tap();
progress.mount("progress", "progress");
answer.mount("answer", "result");
```
