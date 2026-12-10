# Circular actor reference

A Circular pipeline consists of independent, long-running **actors**. Each actor has its own configuration and state. It receives values on **inlets** and emits them on **outlets**. You connect actors with wires. Circular records each arrival before the actor receives it. The actor computes its running state from the arrivals it has accepted, in order.

This reference documents each published actor constructor: what it is for, which ports it
has, which configuration keys it takes, what it remembers between arrivals, and how it
refuses bad input.

This reference covers the public TypeScript API (`@circular/core`) for people and AI agents writing pipelines.

## Restart recovery

After an unexpected daemon exit, each actor replays its recorded arrivals and completes
their missing emissions. An emission already accepted downstream is not delivered as a
second arrival. Resending still follows the destination inlet's capacity and delivery
policy. A recorded Pause keeps pending inputs paused until Resume.

Circular consumes a recorded effect outcome on recovery. If a retryable operation finished before its outcome was recorded, it can run again. An unfinished session turn is recorded as `Interrupted`. The agent can reopen the session without resending that turn. See [Session lifetime and turns](actors/agent.md#session-lifetime-and-turns).

If the journal writer stops, its pipeline becomes unavailable while the daemon keeps
serving. Reads use the retained journal prefix and return an error if it cannot be read.
That pipeline's `pipeline.health` reports
`ArrivalRecorderStopped` (23) in `anchor.storage`; a recorder or System opening failure,
or an unexpected System end, reports `PipelineUnavailable` (38). New edits and injections
are refused with the same code, and lifecycle requests with `PipelineUnavailable`
(16 in the Lifecycle partition). The failed pipeline does not write a normal shutdown
record. On the next boot, a journal prefix without final shutdown evidence is classified
as `Crash`. A local System record refusal submits a `system_record_rejected` diagnostic
in the System column without stopping the writer or other actors.

## When this page and the daemon disagree

Use your running daemon’s catalog. If the daemon rejects a program, its **admission diagnostics** tell you which ports, configuration keys and values it accepts and which settings it requires. If this reference disagrees with a diagnostic, follow the diagnostic.

Each `actor.catalog` row lists the actor's fixed ports. Its `config_schema` matches the `state` field in the `actor.create-inputs` entry for that actor type. It reports either that no
configuration is needed or the schema, draft and missing paths. Rows with fixed ports
and no structural creation requirement report `creatable: true`, including actors
with required settings. For `creatable: false`, read `unavailable_reason`. If the ports depend on config, supply that config to `actor.create-admission` to resolve them. A `pipeline_actor` needs a scope declaration alongside the actor in the SDK program.

The SDK exposes these queries as `actorCatalog(session)` and `actorCreateInputs(session)`
from `@circular/client`. Each `actor.create-admission` result item has one of two forms.

- `[1, { actor_type, authored_actor, config, in_ports, out_ports }]` carries the accepted configuration and its resolved ports.
- `[2, { actor_type, authored_actor, missing }]` lists all required paths missing from the supplied configuration.

Other admission errors are returned as rejections.

## The actors

[Presentation and `.view()`](presentation.md) explains how to set headings, captions, field roles and table columns, show recorded totals, colour incoming messages and supply text for a type's configuration fields.

| Actor | What it does |
| --- | --- |
| [`route`](actors/route.md) | Sends each event to exactly one configured case outlet, or to `unmatched`. |
| [`pipeline_actor`](actors/pipeline_actor.md) | Opens a child scope and exposes the ports declared at that child's boundary. Use the module `source` form to open and edit its children by entering the container on the canvas. |
| [`debounce`](actors/debounce.md) | Holds the latest event and emits it once the input has been quiet for a window. |
| [`alert`](actors/alert.md) | Samples each event and emits a transition when a predicate's held state changes. |
| [`tap`](actors/tap.md) | Passes payloads through unchanged and gives you a named observation point. |
| [`input`](actors/input.md) | Declares an inlet on the pipeline that contains it. |
| [`output`](actors/output.md) | Declares an outlet inside a nested pipeline. Use `projectOutput({ topic })` in the child module. |
| [`replicator`](actors/replicator.md) | Routes events by key to child cells created from a template. |
| [`agent`](actors/agent.md) | Runs turns on a bound external agent harness session or per-turn invocation, one step at a time. |
| [`timer`](actors/timer.md) | Emits one sequenced tick per configured interval, or on demand via `bang`. |
| [`tool_executor`](actors/tool_executor.md) | Executes declared filesystem or process tool calls, each as its own effect. |
| [`notify`](actors/notify.md) | Submits user notifications to a declared program or webhook with a configured minimum interval. |
| [`request`](actors/request.md) | Builds an HTTP request from each event using the actor’s configuration. |
| [`file`](actors/file.md) | Reads/replaces a file on disk (`mode: "rw"`), or tails lines appended to matching files (`mode: "tail"`). |
| [`text`](actors/text.md) | Holds a plain-text or JSON value (`format: "text" \| "json"`), emitting on `bang` (and optionally at startup). |
| [`otlp`](actors/otlp.md) | Receives OTLP/HTTP JSON logs and metrics on a loopback address. |
| [`webhook`](actors/webhook.md) | Receives HTTP `POST` requests on a loopback address and emits `{ body }`. |
| [`match`](actors/match.md) | Splits an envelope's success and failure tags onto two outlets. |
| [`form`](actors/form.md) | Commits a typed draft, filled in by a person, into the graph. See the page for the `fields` configuration limitation. |

## How to read a page

**Ports** — the inlets and outlets and the values they carry. The registration declares the ports. Your program chooses which ones to wire. One inlet and one outlet may be marked *primary*: those are the ones a chained call
connects to when you do not name a port, so `a.tap().tap()` wires primary to primary.
Everything else you wire by name through `handle.in.<port>` and `handle.out.<port>`. When an
input has an answer outlet, its failure usually leaves on that outlet as an Err carrying the
failure's code. Each page lists its exceptions. For example, if a `tool_executor` call has no readable `id`, the actor records the call as a rejected input. The journal also records other inputs rejected by actors or by policy.

**Configuration** — the keys the actor accepts. Each page lists the defaults. If a required key has no default, omitting it causes the declaration to be rejected. Time intervals are integer milliseconds written as `bigint` literals
(`5000n`). Payload paths are arrays of segments: string elements select object keys,
non-negative integer elements select array indices, and an empty array selects the whole
payload.

**State** — what the actor remembers across arrivals. "Stateless." means nothing carries
over from one arrival to the next.

**Rejections** — the named reasons the actor refuses a declaration, an arrival or an
outcome. At commit, the registration checks the literal fields of a declaration,
including one that holds references. At activation it checks the values supplied by
references. A refused reference update leaves a running instance in place.

**Example** — a short example using the public constructor. A name
the snippet uses but does not declare, such as `events` or `upstream`, stands for an
actor you have already declared, for example
`export let events = input({ label: "events" }); events.mount("events", "request");`.
In a root or child module, give each actor its own named export. Inside an exported template function, each actor takes its name from a local binding. Even a final tap needs a name. An unbound allocation is refused with `authoring.prepass.unbound-actor`.

Write config values as literals. The prepass reads arrays, objects and their literal members. Using a shared string constant, interpolating it or joining strings with `+` produces `authoring.prepass.config-not-literal`. Use `ref(handle.out.port)` for config fields supplied by an outlet. If the declaration
also needs a literal at that field, write `ref(handle.out.port, literal)`. The generated
current program preserves both the outlet reference and that literal.

### Two spellings for the same actor

Most constructors can be called two ways:

```ts
import { input, tap } from "@circular/core";

export const someSource = input({ label: "values" });
someSource.mount("values", "request");

// As a standalone constructor, optionally naming the sources for its inlets.
export const a = tap({ event: someSource });

// As a chain method on an upstream endpoint, which wires the primary ports for you.
export const b = someSource.tap();
```

`alert` takes its predicate as a separate first argument. `match` takes a source directly
rather than a configuration object. `tap` takes no configuration at all.
`input`, `output`, `form` and `pipeline_actor` are boundary and container declarations and
have no authored ports of their own.

### Mounting an endpoint

`endpoint.mount(name, role?)` declares an export mount. An input boundary defaults to
`request`. Other endpoints default to the read role `result`; `progress` and `error`
are also read roles. A named inlet can be observed under a read role.

A named inlet whose registration publishes `injectable: true` also accepts an explicit
`request` role. For an agent, `worker.in.keys.mount("terminal-keys", "request")` opens
that inlet for SDK `inject` and `typeKeys`. An injected batch is recorded as a `keys`
arrival. The canvas terminal window uses `typeKeys` to send bytes to the agent's
terminal without recording the batch. The declaration is the same `UpsertExportMount` used by
an input boundary. An inlet without the marker rejects a request mount during SDK
authoring with `authoring.export.role-direction`. The daemon also checks the
registration when admitting the declaration.
To set the PTY grid, an Operator calls `session.interactions.resizeTerminal({ actor, cols, rows })` with the actor's address.
This request needs no mount.

### Capabilities and approval

The table lists the capability grants each actor uses.
For `request`, `notify` and `file`, `actor.create-inputs` publishes `capabilities` as a required slot, and the daemon rejects declarations that omit it with `config.capabilities = <missing>`. For `tool_executor` the slot is optional, because its
tools decide which grants it needs. If `capabilities` omits a required grant, the daemon rejects the declaration and names the missing path, for example `config.capabilities.HttpFetch.approval = <missing>`.
An `agent` can declare `capabilities.Edit` to edit its containing scope. The `otlp` and `webhook` actors use their own settings. Declaring or updating a `webhook` from an agent still requires edit-time **Added access** approval for `NetworkListen` (showing the `listen` address).

| Actor | `capabilities` |
| --- | --- |
| `agent` | Optional `{ Edit: { approval } }` for pipeline edits. Its top-level `approval` governs harness permissions or invocation. |
| `request` | `{ HttpFetch: { approval, hosts? } }` |
| `notify` | `{ UserNotify: { approval } }` |
| `file` (`mode: "rw"`) | `{ FsRead: { approval, roots }, FsWrite: { approval, roots } }` |
| `file` (`mode: "tail"`) | `{ FsRead: { approval, roots } }` |
| `tool_executor` | `FsRead: { approval, roots }` if a tool uses `file_read`, `FsWrite: { approval, roots }` if one uses `file_write`, `ProcessSpawn: { approval, egress? }` if one uses `spawn`; nothing when `tools` is empty |

Every `approval` is exactly `"none"` or `"required"`, and every `roots` is an array of
absolute directories. `egress`, an array of `host`, `host:port` or `host:*` entries, lists the
destinations a spawned program reaches through its process proxy; without `egress` its proxy
admits no destination. An effect of `request`, `notify` or `file` waits for approval
when its grant's `approval` is `"required"`; these actors have no top-level `approval` key, and a
declaration that writes one is refused. A `tool_executor` effect waits when either the tool's
own `approval` or the grant's is `"required"`. A spawn agent has a separate top-level
`approval` policy that defaults to `"none"`. See [Configuration and approval](actors/agent.md#configuration-and-approval).

Force Pause interrupts effects that are waiting for approval. Once the target's result is
recorded, its request disappears from `runtime.approvals` and the actor’s pending requests on the canvas, including after a
restart. This does not deny or consume the approval ledger entry. The interrupted result
remains in `actor.events`; a late decision cannot execute the interrupted effect.

### Wire preprocessing

`map`, `filter`, `bang`, `parse`, `flatten` and `encode` are not actors. They are steps on the
receiving inlet of a wire, and [combinators.md](combinators.md) describes each one.

### Recorded inlet depths

At a replay lens cut (`ReplayRewind`), inlet depths are the values sampled at each
receiving actor's last health transition before the selected cut. The value stays at that
recorded sample between health transitions; it is not an exact measurement at every cut.

The `pipeline.health` row carries these samples in the optional `mailbox_depths` array of
`{edge, depth}`. An absent field means the transition recorded no sample, an empty array
means it measured no wires, and `depth: 0` means it measured an empty inlet.
A past sample contains no mailbox queue count or capacity.
On a live pipeline, `edge.depths` asks the receiving actors for their current depths. Its
`capacity` field is an integer giving that wire's limit. A wire with no declared capacity
has a limit of 64, independent of the other wires entering the same actor.
