# Authoring a Circular pipeline

You are an AI agent working with Circular. Use this guide to author, deploy, observe, pause and
replay a pipeline. The user can watch the pipeline you’re editing, approve requests
and control it from the canvas.

---

## 1. The execution model — read this before you write any code

1. **An active actor runs as a task.** Check `pipeline.health` for its recorded state. Each
   actor holds its own declaration and state, along with the senders for its outgoing wires. It
   runs independently of other actors’ turns.
2. **A pipeline has no built-in completion.** It processes arrivals while running;
   pause and failure are distinct from completion.
3. **Choose how events branch.** Fan out to independent inlet filters when several destinations may accept the same event. Use `route` when each event should go to exactly one case outlet or to `unmatched`.
4. **A wire's transform belongs to the destination, not to the wire.** `map`, `filter`,
   `bang`, `parse`, `flatten` and `encode` are inlet preprocessing on the receiving actor. They are
   not actors, they do not appear as nodes, and they are not a place where a value can sit.
5. **Cycles are ordinary.** A back edge is a plain wire. You can use feedback without a
   separate check for cycles.
6. **The journal defines the pipeline’s current state.** Each arrival is recorded before it enters the actor’s mailbox. Those records determine the current state. An SDK
   file contains the changes to apply. See [Authoring](#5-authoring).

Canvas gestures and SDK programs use the same declaration commands. Read a fresh
authoring snapshot before editing.

## 2. What you are connected to

- **The state directory**, as an absolute path. Never infer it from the working directory
  and never guess between two of them. The socket, configuration, secrets and journals
  belong to one state directory; the daemon’s operating log is stored separately.
- **Whether a daemon is running there**, and whether the pipeline is empty (*genesis*, no
  edit committed yet) or already carries a deployed program.
- **Which pipeline you work on.** A daemon lists its pipelines in `pipeline.roots`, each named by
  its ProjectId; `circular pipeline list --state "$STATE"` prints them as 64 lowercase hex
  characters. Both `circular edit` and `circular template deploy` take that value as
  `--pipeline <hex>`. A session opened with `establish` names it as `hello.target`
  (`{ kind: "Pipeline", project }`). Nothing picks a
  pipeline for you, even when the daemon lists one. `circular pipeline create --state "$STATE"`
  creates another pipeline and prints its ProjectId. A pipeline still opening after the daemon
  started is `opening` in `circular daemon status`; a session that names it waits until it opens.
  Each `pipeline.roots` row has an `unstood` field.
  When it is an array, it lists actors in the applied revision that the root's System knows are not standing.
  Each entry has the same `{scope, local}` key as `actor` in `pipeline.health`.
  The list includes actors the System remembers with `activation_failed` or `recovery_refused`.
  Actors in current replicator cells appear in the list if they fail to start or later stop.
  A cell that fails before the System can identify its members has no entries.
  An empty array means the System knows of no such actors in that revision.
  A value of `null` means the System supplied no list for this root.
  The field is `null` while the root is opening or if it failed to open.
  It is also `null` before the System applies a revision or after execution ends through failure or retirement.
- **What is deployed right now.** `circular edit --state "$STATE" --pipeline "$PIPELINE"`
  reads the program from the daemon into `current.ts`, or `current/main.ts` and its scope
  modules. If the daemon does not answer, opening the session fails.
- **Which agent harnesses the daemon reports** (§4).
- **Versions.** `circular version --state "$STATE"` prints the versions of the CLI and the
  installed daemon executable. Use `circular --version` for the CLI version alone.

Read the deployed code before you change it. Write the whole program for a new pipeline. When editing a deployed pipeline, import what you need from `circular:current` and write only the change.

## 3. Getting a daemon

A state directory must be an absolute path below the user's home, owned by them, with mode
exactly 0700 — no group or other bits. `<state>/config.toml` must have no group/other bits
either (0600), and the path must be short enough that `<state>/daemon.sock` fits in 103
bytes.

A fresh state directory needs no `config.toml`: `request` actors derive allowed HTTP hosts
from their own `url` and optional `capabilities.HttpFetch.hosts`, `tool_executor` actors
authorize their own declared programs, `webhook` actors bind their own
loopback ports, and `notify` actors declare their own program or webhook destination.

Six integer operating values have defaults when omitted: `process.max_concurrent = 8`,
`process.deadline_secs = 1800`, `notify.http_timeout_secs = 20`, and
`runtime_arrivals.arrivals_max_mib = 256`, `arrivals_max_records = 500000`, `total_max_mib = 2048`.
Each pipeline’s runtime journal counts body bytes against `arrivals_max_mib` and records
against `arrivals_max_records`. Both counts include arrivals, emissions, observations and
effects, and continue from their stored values after a restart. `total_max_mib`
applies to the combined sizes of the SQLite database, WAL and SHM files.
Setting one of these keys in `config.toml` overrides only that key’s default. `daemon.health` names each
default in force in `anchor.config_defaults`, an array of `{key, value}` in document order
(`key` is `<table>.<key>`, `value` a UInt; empty when the document sets all six), so read
it before you tell the user which values are in force. The daemon also logs each one as
`circular-daemon: config default used: <key>=<value>`. A wrong value (`0`, a negative
number, a non-integer) is refused with `ConfigRejected: daemon config <path>: <key> …` and
the daemon releases its claim and exits. Do not write a `config.toml` just to restate the
defaults; write a key only when the user wants a different value.

`journal.retain` and `journal.retain_derived` are rejected regardless of their values.
For `journal.retain`, startup fails with
`ConfigRejected: daemon config <path>: unknown config key journal.retain`.
For `journal.retain_derived`, startup fails with
`ConfigRejected: daemon config <path>: unknown config key journal.retain_derived`.

```sh
circular daemon start  --state "$STATE"  # detached, logging outside the state directory
circular daemon status --state "$STATE" --json
circular daemon logs   --state "$STATE"  # the daemon's operating log, not the arrival journal
circular daemon stop   --state "$STATE"
circular-daemon --state "$STATE"         # engine alone in the foreground, logs to stderr
```

A pipeline's own diagnostics are in `"$STATE"/pipelines/<ProjectId hex>/diagnostics.log`, one line per fact, each
beginning `pipeline <ProjectId hex>: `: effect retries, recovery and restore lines, the webhook
listener's address, the shutdown record, and the stderr of the agent harness programs its
actors start (a terminal-mode session's stderr stays on its terminal). When the pipeline fails
after that file opens, the reason is in that file and the daemon's log or stderr gets one line,
`pipeline <ProjectId hex>: failed; the reason is in <that file>`. If a pipeline fails to open, `circular pipeline list` shows the failure in its row. This does not stop any other standing pipeline. If its
identity can’t be read, the row lists the directory as `site`. The daemon writes the reason to
its log or stderr with the prefix `site <name>: `. If `diagnostics.log` can’t be opened, the
daemon writes the pipeline’s messages to its log or stderr with their usual prefix.

`daemon status` reports *running* when a process holds the state directory’s claim file and
*answering* when the daemon responds to both `daemon.health` and `pipeline.roots`. Quitting the UI does not stop the daemon, and
stopping the daemon is **not** pausing the pipeline — see §8.
`daemon.health` is the daemon's own page, read on a daemon session (`{ kind: "Daemon" }`): its
`anchor.config_defaults` lists the operating values the daemon filled from its defaults, and it
has no actor rows. Each pipeline's health is `pipeline.health`, read on that pipeline's session.
`anchor.plan_revision` is the plan revision applied by the live System. It is null for a bounded read or when no live System has an applied revision.
`pipeline.health.items` contains each actor's last recorded health transition: `actor`, `state`,
`reason` (a closed code or null), `since_ms` (UInt), and `record` (the positive UInt arrival-journal
record ordinal, not a commit number or clock). `running`, `waiting` and `backpressure` mean the actor was alive when the state was recorded. `stopped` records a stop. `failed` records an incarnation failure or a failure
to activate. When a reference value is refused before the actor first starts, its reason is
`activation_failed`. The same task can record `running` when an accepted value starts the actor.
An actor without a row is unobserved.
`failed` and `backpressure` require a reason. The reason for `waiting` depends on what the
actor needs. A harness call waiting for a binding reports `harness_unbound`. If the bound
program is missing or isn’t executable, the waiting call reports `harness_unusable`. A config
field that references an outlet with no emission yet gives the waiting reason
`config_unresolved`. A PTY session opening without a previous session end reports
`hook_channel_pending` if the incarnation isn’t closing. This reason lasts until
`session_opened` arrives or that opening settles. A turn refused for `authentication_required`
or `quota_exhausted` leaves the actor waiting with that reason until a later turn completes. Changing only
`capabilities.Edit.approval` keeps the current incarnation and session. Other config edits start a
new incarnation. Its health reflects its own turns. An agent whose incarnation is not closing reports `waiting` with `session_refused`
when its last session settled with `harness_refused`, including working-folder or account preparation
refusal before opening and refusals after opening, or `session_ended` when it ended otherwise.
The next session’s `session_opened` clears either reason. If opening ends before that event,
the earlier reason remains until the new opening settles. Daemon restart and Force Pause do not end
a session: the agent reopens a session that had not ended, and that reopening keeps only the reason
the interrupted opening already carried (otherwise a PTY session reports `hook_channel_pending`
until `session_opened`).
If several reasons apply, `waiting` reports the first that matches in the following order.
First comes `config_unresolved`, followed by a binding wait (`harness_unbound`,
`harness_unusable`, `terminal_unbound` or `terminal_unusable`), then `hook_channel_pending`,
then `authentication_required` or `quota_exhausted`, then `session_refused` or `session_ended`.
Next comes `input_line_dirty` if an open session has no running turn and its line is dirty
from a `keys` batch or terminal window input, or `question_pending` if a running turn is waiting for an answer to a harness
question. Last is `edit_pending` for a submitted edit awaiting an answer.
The edit remains pending across session endings and incarnation changes until its answer is processed.
Otherwise `waiting` carries null. `running` and `stopped`
carry null. No elapsed-time threshold
changes health: inactivity is shown by the arrival rate, and the same journal prefix gives the same
health answer. These rows report recorded facts, not a heartbeat or proof that the process is alive now.
In `pipeline.health`, `anchor.journal` reports storage usage and ceiling crossings for that pipeline’s arrival journal. Its
`ceiling` is null, or the recorded crossing `{code, record, since_ms}` where `code` is a
`journal.<ceilings>_exceeded` code naming every `runtime_arrivals` ceiling crossed. Its
`usage` is null when no run was issued, and otherwise six UInts: `bytes`, `records` and
`file_bytes` measured now, and the configured `arrivals_max_bytes`, `arrivals_max_records` and
`total_max_bytes`. Crossing a ceiling raises an alarm. The crossing itself neither rejects input nor stops processing. The user decides what to free.

To diagnose a problem, run `circular doctor --state "$STATE"`. Each row gives a code and a line
describing what the command measured, with a remedy when available. It installs nothing and writes no
settings file. If the daemon responds, `circular doctor` asks it to run each harness’s declared
sign-in check and reports each result in an `agent-cli.login` row. The check runs inside the
same boundary as a turn and may write the harness's own files in its login home.
It marks what it could not measure `unknown` rather than passing it. With `--pipeline <hex>` it also reads that pipeline's rows.
`circular bugreport --state "$STATE"` writes those rows plus versions, the daemon's data and a
redacted operating-log tail into one local file, and uploads nothing. With `--pipeline <hex>`
it also writes that pipeline's `pipeline.health`, the number of journal records on the first
page (up to 4,096, with `complete: false` when more remain), and a redacted tail
of that pipeline's lines in its `diagnostics.log`; without it, no pipeline's records or
diagnostics are collected.

## 4. Bind an agent harness

An `agent` actor can be standing without a harness binding. Its harness calls wait for a binding.
While a call waits, the actor’s `pipeline.health` row shows `waiting` with reason
`harness_unbound`. Codex and Claude spawn agents open a session when their lifetime starts.
Pi does the same on its default terminal transport.
An unbound opening waits even before the first turn.
With `transport: "pipe"`, pi starts a process per turn, so the actor can appear idle between invocations. Read `agent.harnesses` for the binding.
When the bound program
does not exist or is not an executable file, the call is not started: it waits the same way, with
reason `harness_unusable` and detail code `agent_harness.program_not_executable`, until a binding
is sent again (`SetAgentHarness` accepts only an executable program) or the daemon restarts.

Installing an agent CLI, signing in to it and binding it are separate steps.
To register a custom CLI, put its adapter declaration in `<state>/harnesses/<name>.toml`
and restart the daemon with that `--state` directory. Check `agent.harness-candidates`
for the name, then bind its executable. [Custom harness declarations](reference/actors/agent.md#custom-harness-declarations)

When the user opens a root with no authored commit in any project, the floating canvas shows
**Harness** for choosing the central agent’s harness. The user presses **Start** there or on
**Sign-in** if the check reports a signed-out program. **Start** reads the login shell’s `PATH`,
lists harnesses and binds eligible programs before deploying `terminal-agent` and then
`getting-started`. Discovery fills missing bindings and skips unsupported candidates for
other harnesses. Choosing a different executable with **Choose…** replaces that harness’s saved path. The shortcuts appear once afterward and reopen with **?**.
If the `PATH` read fails, setup continues with binding and deployment. The pipeline line at the bottom left of the canvas
shows the reason until **Refresh** reads the path successfully in **File ▸ Project Settings…**, where the user can see
the reason and cause and change the program or its home.

For an agent left **Waiting for binding**, press its name on the floating canvas and hold
**Bind** in its list, or use `circular harness bind`.
The daemon saves each binding in the state directory, under `[agent] harnesses` in
`<state>/config.toml`. It is not a declaration: no edit carries it and the journal records
nothing of it.
On the floating canvas, open the list under the agent’s name. **Bind** binds the program the
daemon found, and **Unbind** removes the binding.
From a terminal, use `circular harness bind`.
Open **File → Project Settings…** to review harness bindings. From a terminal, run
`circular harness list --state "$STATE"` to read saved bindings (`daemon.harnesses`) and the
first install location where the daemon found each CLI (`found`). The Login column shows the
sign-in check results. Use
`circular harness bind <name> --program <absolute path> --state "$STATE"` to bind a program and
`circular harness unbind <name> --state "$STATE"` to remove its binding. The UI, the CLI and
`setAgentHarness` in `@circular/client` send the same daemon command, `SetAgentHarness`, on a
daemon session; it is not a second authoring surface. The daemon holds one set of bindings for
all its pipelines. Its acceptance means the binding was saved; each pipeline then applies it on
its own and reports the outcome in its `agent.harnesses` rows. A binding change reaches an open
spawn session at its next turn: a running turn finishes on the old binding, and the next turn
restarts the harness process on the new one, records a `notification` with reason `rebound` (a
pool account change records `account_selected` instead), and resumes the same conversation, or
records `resume_refused` and starts a new one when the new home does not have it. A
`transport: "pty"` session applies the change at its next opening; a per-turn invocation uses it
on the next invocation. You supply the name and absolute program path the user gives you.

Codex and Claude declare the harness setting `home: user | circular`, defaulting
to `user`. `user` passes no home variable, so the harness uses its own home and login;
Codex then reads its MCP servers and model settings from there, while Claude's session
disables hooks and uses `--strict-mcp-config`. Before opening a Codex terminal, Circular writes
any missing or changed trust hashes for its session-flag hooks to the selected home's `config.toml`.
Codex shows other hooks awaiting review in the terminal window.
`circular` selects a separate home under the
state directory, and each harness needs one login in that home.
Choose it with `--setting home=circular` on `harness bind`, or with
`setAgentHarness(session, { name, program, settings: { home: "circular" } })`.
The [agent reference](reference/actors/agent.md#harness-binding-and-home) gives the paths
and login commands. This is a binding setting, not an actor config key.

A PTY agent can use a named terminal. The first `circular terminal bind` for that name needs a TOML file passed with `--declaration`. Its `name` must match the binding. It can supply `args`, text settings in `[settings]` and `egress` in `[boundary]`. The daemon saves the declaration with the executable in the `[agent]` table’s `terminals` array in `<state>/config.toml`. See [Terminal bindings](DATA.md#terminal-bindings).

Open an agent’s requests from its name in its scope on the canvas.

Session turns expose progress, permissions and questions through `record`, Circular tool
calls through `tool_request`, and final output through `result`. The `control` port accepts
`interrupt`, `steer`, `answer` and permission `decide`. For session harnesses,
`approval: "required"` holds permission replies on the agent’s window until approved or rejected; `"control"` waits for a
matching `decide`, and `"none"` replies allow. `records` publishes each recorded approval
opening as `{cursor, approval: {item, emitter, target_effect, cause}}`, without `fact`.
These fields use the same carriers as `runtime.approvals`; `cause` is null when the
emitter has no named arrival coordinate. See the
[agent reference](reference/actors/agent.md#spawn-session) for event shapes and budgets.

Then query the pipeline for the harness names. On a pipeline's session the daemon answers `agent.harnesses` with
one row per name: the program that pipeline holds (`program`), the program saved in
`config.toml` (`saved`), either of which can be null, and `application`, the outcome of that
pipeline applying the last saved request it received (`pending`, `applied`, `failed` or
`unavailable`). `login` and `saved_login` are the daemon's login rows for the held and the
saved program, each null without that binding; read with Null args, every row's reason is
`not_checked`. `application.request` names that request's saved `program`, `settings` and `pool`
(null without an account pool), and is null for the binding the pipeline read when it opened. A
bind is accepted before a pipeline applies it, so right after a bind the row can still show an
earlier request's application. Read `application` as your bind's outcome only when
`request.program`, `request.settings` and `request.pool` equal `saved`, `saved_settings` and
`saved_pool`. With a null `request` it is the outcome of the binding read at
opening, which until the pipeline receives your bind can be the earlier one. On a
daemon session, `daemon.harnesses` lists the saved bindings alone. Use a reported name **verbatim**. Do not translate a CLI name
into a harness name. A rejected query means the bindings are *unknown*, not empty — never
fill an empty list with the `reference` executor, which exists only for deterministic tests
and is not a provider.

## 5. Authoring

Use a top-level named export for each actor you create. Limit each initializer to one allocation. Read `actor.catalog` for actor metadata and fixed ports. For each actor type,
`config_schema` contains the same value as `state` in the `actor.create-inputs` row.
`@circular/client` provides `actorCatalog(session)` and `actorCreateInputs(session)` for these
queries.
Read the local package declarations and admission diagnostics. Do not invent configuration keys
or port names.

**First example — observing inputs.** An input sends values through a debounce actor to a tap where you can observe settled values.

```ts
import { input } from "@circular/core";
export let source = input({ label: "values" });
export let settled = source.debounce({ delay: 250n });
export let result = settled.out.event.tap();
source.mount("values", "request");
result.mount("settled-values", "result");
```

`source.debounce(...)` wires the primary outlet to the primary inlet. `settled.out.event`
names an outlet explicitly. Use `mount` with the `request` role on an input boundary or an
inlet the catalog marks `injectable` to define where you can inject values. A `result` mount
gives you a place to observe values.
`actor.events` can also report actor activity without a mount name.

**Second example — branching.**

```ts
import { input } from "@circular/core";
export let events = input({ label: "events" });
export let failures = events.filter("event.level == 'error'").tap();
export let slow = events.filter("event.ms > 1000").tap();
events.mount("events", "request");
failures.mount("failures", "result");
slow.mount("slow", "result");
```

Each tap receives the event at its inlet and emits it if its own filter passes. A slow error can reach both outputs. Scanning `failures` or `slow` shows arrivals before the filter. To see what passed, connect another tap to that branch’s output and scan a mount on the downstream tap.

Map and filter accept CEL strings or supported single-expression arrow functions, which
the prepass lowers to CEL. Unsupported callback syntax is refused before deployment.
Inside a `map` or `filter` string the arriving value is named `event`, whatever the inlet
is called; no other name is declared, so `value.level` is refused at admission.
`reference/combinators.md` describes `map`, `filter`, `bang`, `parse`, `flatten` and `encode`.

## 6. Deploying

Use the installed CLI to open an edit session, check or apply a saved program, or rerun the
recovery copy from an earlier approval.

```text
circular edit --state <dir> --pipeline <hex>
circular edit --state <dir> --pipeline <hex> --session <dir> [--program <relative.ts>] (--dry-run | --approve)
circular edit --state <dir> --pipeline <hex> --rollback <approval-*/current.ts> [--dry-run | --approve]
```

After a successful approval, `previous` points to the reconstruction just before the commit, `current` to the refreshed program, and `program` to the exact entry preserved with its modules in `approval-*/submitted/`. `--rollback` applies the earlier reconstruction as a new edit against the current anchor. Actors added since then remain unless explicitly removed.

With `--session`, the default program is `proposal.ts`. Pass `--approve` after user approval.
The installed host takes a fresh authoring snapshot, performs admission and sends the
program's commands as one edit request. When that
request's answer is lost with its connection, the CLI sends the same request once more under
the same key on a new session; the daemon answers a key it already committed with the first
answer. Resending a rejected edit with the same request and key returns the same rejection.
The CLI waits for recorded adoption before reporting success. An edit whose answer is
still lost has an unknown outcome that must be checked.

When an edit is rejected, read the diagnostic and report it. Do not retry it differently
until you know why it was refused.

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

## 7. Observing

A commit records declarations. Arrivals show the revision under which an input entered;
use `pipeline.health` to inspect recorded actor health. Every query and subscription in this
section is read on the pipeline's session. Read `argument` and `paging` in `query.catalog` for the registration you want. `authoring-snapshot` takes a `scope` and reports `authoring_revision` in its anchor. The SDK exposes it as `value.anchor.authoringRevision` on an accepted `session.authoringSnapshot` result. For candidate ports, use the actor address in an accepted `authoring.edit-admission` row, or `authored_actor` in an `actor.create-admission` row.
`actor.latest-emissions` takes Null args. It uses the same cut and anchor as `actor.events`. For each actor it selects the latest recorded emission on each outlet within the cut, then groups those emissions by causing arrival. The last emission in record order heads each row. Its `turn_emissions` array contains the group’s other emissions in record order and is empty for a group of one. One actor can therefore appear in several rows.
`actor.latest-received` takes `{actor}` and returns one Complete page with one `{arrival, elements, edge_arrivals}` item. `arrival` is the latest delivery on a declared edge or external injection with at least one passing inlet element. `elements` lists the inlet preprocessing results for that arrival. If no such arrival exists, `arrival` is Null and `elements` is `[]`. `edge_arrivals` lists one `[edge, index]` pair per declared inlet edge with a recorded arrival. `index` is the last recorded arrival index on that edge. `edge` is `[1, from, to, ordinal]`, with `{actor, port}` at each endpoint.
`records` queries and subscriptions return each rejected input in `dead_letter` with the same
`at` record stamp as its `dead.letters` row. They return approval openings as
`{cursor, approval}`.
The approval carries `item`, `emitter`, `target_effect` and nullable `cause` from the
recorded request. Within a commit, recorded arrivals precede openings in operation order.
Resume from the item's opaque cursor to read the next item.

For open requests, query `runtime.approvals` with null arguments. Pass the selected row’s `item` and `project` to `decideApproval` with `Approve` or `Deny`. `sdk/typescript/packages/client/README.md` shows how to page through the queue and send the decision. Release a held query with `release()`. For an `openSubscription` stream, use `close()` to wait for the closing reply or `release()` to let it go without waiting.

Before opening any subscription, run a **finite query**. Read a bounded page and stop. A subscription left open can keep your process waiting indefinitely.
`arrival.scan` takes the name of a mount in the root scope and reads recorded data arrivals before inlet
preprocessing. It omits activation, edit and stop arrivals on `_lifecycle`. Each returned
arrival carries `role`, `kind`, `origin`, `actor`, `index`, `observed_at_ms`, `at`,
`causal_parents` and `result`. Optional fields include `port`, `edge` and `occasion`.
A readable row includes `body` and any recorded `approval` or `ticket`.
If the daemon cannot read an arrival's body, the row carries `body_unreadable: {code, slot}`.
The row omits `body`, `approval` and `ticket`.
`kind` remains the recorded origin kind; `origin` remains
external-origin bytes or null. `result` is the recorded arrival envelope, in the same
`[UInt(1)]` or `[UInt(2), reason]` spelling as an actor emission. Read its failure with
`envelopeResultReason(row.result)`. On a readable effect outcome arrival, `body.ok` describes the effect's settlement.
Use those stamps to link a result back to the request that produced it. Do not pair a
result to a request by position.

An empty page can coexist with recorded `_lifecycle` arrivals. An empty page alone cannot tell you whether the computation succeeded or failed. Silence from an actor is not
failure either — an upstream that has nothing to send is idle, which is a normal state.
Use the records to distinguish health, idleness and death. Elapsed time alone cannot establish any of them.

Saving means writing a program file inside the state directory. Loading means reading it
back and executing it through the host again. **A file is not a deployment**, and a file
you generated is not the authority on what is standing. Preserve the user's saved versions
and the original before a substantial change.

The templates are SDK programs. Run `circular template list` to see which ones are installed.
`circular template deploy <name> --state "$STATE" --pipeline <hex>` fills in the template
settings and saves the prepared TypeScript in the state directory’s `edit/` directory. It applies the code through the same host
as `circular edit --approve`. The JSON answer names the session, submitted program, current
reconstruction, commit delta, declared `webhooks` and `actors`: the declared addresses as
`{scope, local}`, with named scope segments written as `{name}`. Use that session's SDK files
for further edits. Read the template's README for required arguments. For the tutorial, deploy
`terminal-agent` first to place the agent and Activity, then `getting-started` to start the local shop and add the note.
The agent can take a free-form request immediately. When the person asks for the tour, follow `GUIDE.md` to build the monitor,
connect the response-time wire, and bring in Coder and the four QA workers. Both templates deploy in
the same pipeline’s root without `--scope`. For the other shipped templates, `--scope` selects the container to create or update.
If the daemon doesn’t respond or the commit outcome is unknown, the command exits with code 4. Read the reported reason before retrying.

## 8. Pausing and replaying

**Pausing is a manual user interrupt.** Neither a deploy nor an edit pauses the
pipeline. Untouched actors keep running during an edit. An edited actor can apply a config
change in place or start a new incarnation. Do not pause the pipeline for ordinary changes.

Its default is *Pause*: new intake stops, and the response does not wait for in-flight
work. In-flight effects can finish during Pause. Their outcomes are recorded but remain
unconsumed until Resume. *Force Pause* cancels current effects. Resuming is an explicit
action with an empty request body. From the SDK it is one call on an established session:

```js
await session.exchange("Lifecycle", "Resume", {});
```

The response is a `LifecycleResult`. `[1n, 1n]` means Resumed and `[1n, 2n]` means Paused. If
you receive `[2n, { code, message }]`, report the refusal exactly as returned.

Killing the daemon process is **not** Pause. Restart preserves the recorded intent.
Paused pipelines remain paused. Pipelines whose recorded intent is *Running* resume when the
daemon restarts with the same state directory.

Replay reads journal records. For replay or rewind, pass back the entire `answer.target` from
`timeline.at`, including its per-actor cut and revision epoch. Do not substitute a millisecond
value or compute your own position. A cut without its revision epoch is refused.
A cut carries the project of the pipeline it was read in, and another pipeline's session
refuses it with code 42.
Observational replay is not a second live injection.

Replay consumes recorded effect outcomes without repeating completed effects. It does
not undo effects that reached the outside world.

## 9. Limits you work under

- **Never read, copy, print or move credentials.** Harness authentication belongs to the
  user's own CLI.
- **Never set an environment variable to select behavior.** Options come from arguments,
  from `config.toml`, or from an actor's own configuration. Nothing here is configured by
  the environment.
- **Write only inside the state directory** the user named. The edit session's `current.ts` (or `current/`)
  is a read-only copy refreshed from the daemon after each approval. Write changes in
  `proposal.ts`. Do not access another application’s state directory.
- **Never edit a journal.** The journal is the record of what happened. Editing it would
  falsify that record.
- **Do not call a real provider to test something.**
- **Process tools run with a scrubbed environment.** A `tool_executor` tool with
  `effect: "spawn"` needs an absolute program path, and the child inherits neither `HOME` nor
  `PATH`. Use absolute paths inside the tool script too, and test it with
  `env -i /absolute/path/to/tool` before deploying. Its local proxy admits only the
  destinations in `capabilities.ProcessSpawn.egress`, none without it, and the OS boundary
  blocks direct socket connections.
- **Report a rejection; do not route around it.** An incomplete snapshot, an unsupported
  declaration, a refused query — say what came back. If a read fails, report the failure. If
  there is no answer, report the outcome as unknown. Never infer an empty pipeline from a
  failed read.

## 10. What Circular is not

1. Actors run continuously; a trigger does not start a run that later ends.
2. Branching is unconditional fan-out with a filter at each destination, not a conditional
   node.
3. Transformation on a wire belongs to the destination's inlet, not to a node in between.
4. Cycles and feedback are ordinary structure, not a violation to be checked for.
5. The canvas shows the running program itself; editing it edits what is running, and no
   global stop is involved.
6. The journal defines the current state; an SDK file is a sequence of change verbs, not a
   source of truth you can diff against the pipeline.
7. Replay is deterministic for the recorded events. Live execution can produce different
   results.
8. Nesting is a scope and a navigation boundary, not a second runtime inside the first.

## 11. Where else to look

The paths below are relative to this file.

| | |
|---|---|
| `QUICKSTART.md` | how to install Circular and observe a running pipeline |
| `reference/actors/` | one page per actor: ports, configuration, state, rejections, example |
| `reference/combinators.md` | `map`, `filter`, `bang`, `parse`, `flatten` and `encode`: what each does to a value and what happens when it fails |
| `README.md` | what Circular is, and how to install it |
| `sdk/typescript/templates/<name>/README.md` | a complete pipeline you can deploy and then read; `circular template list` names the ones this installation ships and `circular template deploy <name> --state "$STATE" --pipeline <hex>` runs one |
| `DATA.md`, `VERSIONING.md` | what leaves your machine and what can change between versions |
