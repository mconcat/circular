---
name: circular
description: Build, change, observe or explain a Circular actor pipeline, including from an agent actor running inside it.
---

# Circular

Use this when the user asks you to build, change, observe or explain a Circular pipeline.
A pipeline is a set of actor tasks hosted by the Circular daemon on the user’s machine.
You change it with a short TypeScript program; the user watches and steers the same pipeline
on the canvas.

## When running as an agent actor in Circular

If Circular installed this copy of the skill in your node folder, you’re already running as an
agent actor in a Circular pipeline. Sections 1–3 describe editing a program file from
outside the pipeline. The SDK example in section 3 also works in the node folder’s `edit.ts`.

When your node folder contains `EDITING.md` and `current.ts` (or `current/main.ts`
with its modules), read `EDITING.md` and request changes through `edit.ts` as it
describes. Only an agent whose config grants `Edit` receives those editing files;
without that capability, this agent cannot edit the pipeline. `EDITING.md` also
describes failures to write the current program.

In the instructions file for any harness that accepts `instructions`, each
`{node_folder}` expands to the absolute path to that agent's node folder.

For Circular's authoring rules and actor details, read the public `AGENTS.md` and
`reference/`. In a copy placed by Circular, the appended “Documents in this
installation” section gives their absolute locations. If you followed the copy
instructions in `QUICKSTART.md`, those documents are in the parent of the
`skills/` directory that contained the original skill folder.

## 1. Know the state directory

When a Circular command takes a state directory, pass it explicitly with
`--state <absolute directory>`. Ask the user which state directory to use if you were not told. Check it before
anything else:

```sh
STATE="<absolute-state-directory>"
circular daemon status --state "$STATE" --json
```

If no daemon is running and the user wants one, run `circular daemon start --state "$STATE"`.
`circular doctor --state "$STATE"` explains what is wrong. It installs no package and writes no
settings file. If the daemon responds, `circular doctor` asks it to run each harness’s declared
sign-in check. The check runs inside the same boundary as a turn and may write the harness’s
own files in its login home.

A daemon hosts one or more pipelines, each named by its ProjectId. Commands that read or change
a specific pipeline require `--pipeline <hex>`, even if the daemon lists only one. You must
choose the target explicitly. Ask the user which pipeline to use if you were not told:

```sh
circular pipeline list --state "$STATE"   # Shows identity, execution, lifecycle and any actors reported as not standing.
# To create another pipeline, run circular pipeline create --state "$STATE" and use the ID it prints.
# To pause or resume a pipeline manually, run circular pipeline pause|resume --state "$STATE" --pipeline "$PIPELINE" [--force].
```

## 2. Open an authoring session

```sh
PIPELINE="<the ProjectId the user chose, 64 hex characters>"
circular edit --state "$STATE" --pipeline "$PIPELINE"
```

The command prints the path of the session under `$STATE/edit/`. Read `current.ts`
(or `current/main.ts` with its scope modules) and write your change in `proposal.ts`.
The current file is a read-only copy. Programs read `circular:current` from the daemon when they run.
If the snapshot has no commands, `current.ts` contains an empty program. If the daemon does
not answer, opening the session fails.
The command prints the `--dry-run` and `--approve` commands for the saved proposal.

## 3. Write only the change

Read the current program for the scope you’re editing. This example observes records from a PTY agent. Use it when the root contains the `agent` from the `terminal-agent` template with its `record` outlet, and `record_tap` is a new name.

```ts
import { agent } from "circular:current";
export const record_tap = agent.out.record.tap();
```

Actors you leave out of the program stay as they are. For a new pipeline,
write the whole program. SDK constructors and methods are camelCase (`toolExecutor`,
`pipelineActor`). `actor.catalog` publishes actor metadata and fixed ports. For each actor type,
`config_schema` contains the same value as `state` in the `actor.create-inputs` row. `@circular/client`
provides `actorCatalog(session)` and `actorCreateInputs(session)` for these queries.
`creatable: false` gives an `unavailable_reason`. For ports that depend on configuration, submit the config to `actor.create-admission` to see the resolved ports. Declare a `pipeline_actor` together with its child scope.

If deployment is refused, report the diagnostic and fix the problem it identifies. Do not
retry it in another form until you know why it was refused.

## 4. The model, in five lines

1. An active actor runs as a task; a pipeline has no built-in completion.
2. Fan out and filter at each inlet when branches can overlap. Use `route` to choose one case outlet or `unmatched`.
3. `map`, `filter`, `bang`, `parse`, `flatten` and `encode` belong to the receiving inlet; they are not
   actors. `map` and `filter` take CEL strings or supported single-expression arrow functions.
   In a CEL string, the arriving value is named `event`.
4. The wire that closes a feedback loop is an ordinary wire. Cycles need no separate declaration or check.
5. The journal defines the pipeline’s current state. A file you wrote is not a deployment.

A commit records declarations; arrivals show recorded input, and `pipeline.health`, read on
that pipeline's session, reports its recorded actor health (`daemon.health` is the daemon's own
page and has no actor rows). From the CLI, read recorded events or rejected inputs directly with
`circular journal --state "$STATE" --pipeline "$PIPELINE" [--rejected] [--actor <name>] [--limit <n>] [--json]`.
Over the client SDK, read a bounded page with `arrival.scan`, naming a registered mount,
before you open any subscription. Its rows carry the receiving `actor`, `index`,
`observed_at_ms`, recorded `at` and `causal_parents`, and envelope `result`.
Rows include `port`, `edge` and `occasion` when recorded.
A readable row includes `body` and any recorded `approval` or `ticket`.
If the daemon cannot read an arrival's body, the row carries `body_unreadable: {code, slot}`.
The row omits `body`, `approval` and `ticket`.
The scan keeps its export `role`, origin `kind` and external-origin bytes or null in `origin`.
Use `envelopeResultReason(row.result)` for the envelope failure.
On a readable settlement, `body.ok` describes the effect's outcome.

## 5. Limits

- Do not read, copy or print credentials, and do not set environment variables to select
  behavior.
- Write only inside the state directory. The edit session's `current.ts` (or `current/`)
  is a read-only copy. Outside the pipeline write changes in `proposal.ts`. Inside an agent actor follow its `EDITING.md`.
- Do not deploy, pause or edit the pipeline unless the user asked for it.
- An `agent` actor runs the program the user bound to its harness name
  (`circular harness list --state "$STATE"` reads the bindings); use a reported name as it is.
  Bind or unbind (`circular harness bind|unbind`) only when the user asks, with the name and
  absolute program path the user gives.
