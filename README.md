# Circular

<p align="center">
<img alt="status: alpha" src="https://img.shields.io/badge/status-alpha-20242c">
<img alt="platform: macOS on Apple Silicon" src="https://img.shields.io/badge/platform-macOS%20%7C%20Apple%20Silicon-20242c">
<img alt="license: MIT" src="https://img.shields.io/badge/license-MIT-20242c">
</p>

**A (meta)circular agent harness.**

The graph on the canvas is the program that runs around your agent. Each actor has its own mailbox, so a tool can answer later and an agent can send the result back along a wire. You can rewire that exchange on the canvas, or the agent can edit it in TypeScript, while the other actors keep running.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/mconcat/circular/v0.1.0-alpha.2/scripts/install.sh | sh
```

On an Apple Silicon Mac, the installer uses Node.js 22.12 or newer and the Xcode command-line tools. It installs the CLI and the desktop app. [Installation prerequisites](QUICKSTART.md#prerequisites)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="media/floating-canvas-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="media/floating-canvas-light.png">
  <img alt="Floating canvas with a terminal agent, wired instruments and a request to approve added access" src="media/floating-canvas-light.png">
</picture>

## Same verbs, two spellings

Measure the demo shop’s product list once a minute. A slow response goes to Coder for repair. Coder’s reply sends a fresh request to the shop. The example uses a bound `claude` harness. Replace `/path/to/circular-shop` with the absolute path to the prepared shop folder.

```ts
import { agent, request, tap, timer } from "@circular/core";
export const poll = timer({ every: 60000n });
export const probe = request({
  method: "get", url: "http://127.0.0.1:18770/api/measure?call=products",
  capabilities: { HttpFetch: { approval: "none" } },
});
export const samples = tap();
export const coder = agent({ harness: "claude", transport: "pty", result: "bytes",
  working_folder: "/path/to/circular-shop", approval: "required" });
poll.out.tick.into(probe);
probe.out.response.parse({ decoder: "json", field: "body" }).into(samples);
samples.out.event.filter("event.took_ms >= 300")
  .map("'Fix the slow product list in shop.mjs.'").into(coder.in.turn);
coder.out.result.into(probe);
```

On the canvas, draw the wire from Coder’s result to the request inlet. That gesture makes the same edit as the last line.

## How it works

- **Independent async actors and inlet wires.** Each actor runs as a standing task with its own mailbox and permission boundary. A wire’s `map`, `filter` and `parse` steps run at the receiving inlet.
- **Cycles without ceremony.** Any outlet can feed a compatible inlet upstream. Actors keep their place when the exchange goes quiet and handle the next message when it arrives.
- **Journal before mailbox.** Each actor records arrivals in its own sequence before they enter its mailbox. Folding the append-only journal reconstructs state. Replay reads recorded tool and model outcomes without repeating the calls.
- **Metacircular `eval / apply`.** Circular evaluates an agent’s TypeScript edit into the declaration verbs you use on the canvas. Applying them changes the running harness, including the agent’s own wiring. An edit that adds external access waits for a person to approve it.

## Your first five minutes

1. **Open the app.** After installation, open `~/Applications/Circular.app`. Choose your existing `claude`, `codex`, `agy` (Gemini), `opencode` or `pi` harness — or declare another CLI in `<state>/harnesses/<name>.toml` — and press **Start**. Circular uses your local login.
2. **Build something, or say “Start the tutorial”.** **Start** deploys Getting Started and starts a local demo shop in the background (`pi` omits the agent’s tutorial instructions). Review **Added access**, wire the shop’s response time to an instrument and connect failed QA reports to a second agent named **Coder**. Follow the next QA reports to see whether the repair worked.
3. **Inspect and edit.** Follow a value back to its recorded arrival, pause the pipeline or replay an exchange. To change the wiring again, use the canvas or open the same pipeline with `circular edit --state "$STATE" --pipeline "$PIPELINE"`. [Quickstart](QUICKSTART.md)

## Shipped templates

| Template | What it does |
| --- | --- |
| [Getting Started](sdk/typescript/templates/getting-started/README.md) | An optional tutorial that prepares a local shop and guides you through wiring measurements, QA reports and Coder into a repair loop. |
| [Terminal Agent](sdk/typescript/templates/terminal-agent/README.md) | Places your bound agent and its Activity transcript on the root canvas. |
| [Astronomy Shop On-Call](sdk/typescript/templates/otel-astronomy/README.md) | Watches the OpenTelemetry demo shop’s metrics, investigates failed orders and checks the service after an approved rollback. |
| [Incident Autopilot](sdk/typescript/templates/incident-autopilot/README.md) | Receives a Grafana alert by webhook, runs remediation, verifies the result and reports resolution or escalation. |
| [Agent Session Monitor](sdk/typescript/templates/agent-session-monitor/README.md) | Classifies scrubbed OTLP log batches and records incoming metrics batches. |
| [Hermes Dashboard](sdk/typescript/templates/hermes-dashboard/README.md) | Tails a fleet’s Hermes logs and shows each agent’s activity, quiet periods and contention markers. |

Run `circular template list` to see the installed templates.

## Documentation

| Document | Use it to |
| --- | --- |
| [Quickstart](QUICKSTART.md) | Install Circular, bind a harness, edit a pipeline and replay an exchange. |
| [Agent authoring guide](AGENTS.md) | Work with actors, inlets, capabilities and live edits. |
| [Actor reference](reference/) | Look up ports, configuration, state and rejection reasons. |
| [Circular skill](skills/circular/SKILL.md) | Work on a local pipeline from an agent session. |
| [Authoring skill](skills/circular-authoring/SKILL.md) | Write SDK edits using worked examples. |
| [Data](DATA.md) | Check what Circular stores and what can leave the machine. |
| [Versioning](VERSIONING.md) | Check platform support and upgrade procedures. |
| [Contributing](CONTRIBUTING.md) | Build Circular and run its tests. |
| [MIT license](LICENSE) | Read the distribution terms. |

## Build from source

Use Rust stable 1.95 or newer, Node.js 22.12 or newer with npm 10, the Xcode command-line tools and Python 3.9 or newer.

```sh
cargo build -p engine --bin circular-daemon
(cd sdk/typescript && npm install)
```

The daemon is `target/debug/circular-daemon`. Run the CLI with `node sdk/typescript/circular.mjs`. To install the committed checkout and build the daemon locally, use `scripts/install.sh --source .`. [Contributor guide](CONTRIBUTING.md)

<a name="known-issues-alpha"></a>
<details>
<summary><strong>Known issues (alpha)</strong> — click to expand</summary>

- **Alive** describes the actor’s recorded health. A failed wire- or terminal-started agent turn sends an Err on `result`; a failed harness-initiated turn is recorded on `record`.
  The floating window can show a failure beside its name when its view has read one.
  A `pi` agent with `transport: "pipe"` also records a failed turn as its effect result. For a session agent, inspect `result` or the actor’s row in **Journal & Replay** for the turn’s outcome.
- The `tap` transcript and the `notify` view show the values their inlets passed. To inspect the
  original arrival before a wire’s steps, use `arrival.scan` on a root mount.
- If the daemon stops before it records an outcome, recovery can repeat an HTTP request,
  a notification or a single-call agent invocation. It records unfinished session turns as
  interrupted and reopens a session that had not ended.
- If an actor cannot restore its recorded state, a restart can fail again on the same
  records. Editing that actor's declaration or wiring causes a new activation attempt.
- On clean shutdown and periodic compaction, the daemon writes a recovery checkpoint under
  `<state>/pipelines/<id>/cache/`. When that checkpoint matches the recorded journal cut,
  restart reads and folds only the journal tail after the checkpoint. If the cache is missing
  or does not match, restart rebuilds recovery state from the full journal once and compacts
  the in-memory tail after startup. An actor whose checkpoint cache matches its recorded
  arrivals replays only the arrivals after that checkpoint, including after a wiring edit.
  If the cache can’t verify an actor’s state, that actor replays its arrivals from the journal
  since deployment or its last replacement by an edit. This applies to `replicator` cells,
  actors with `config_refs` or undelivered output, and actors holding an unfinished call.
- `file` (`mode: "tail"`) checks for rewrites using the last consumed line's fingerprint and the
  file's length and modification time. A rewrite that preserves that line's bytes and position
  while changing only earlier bytes can go undetected, including across daemon restarts.
  After the first poll, including after a restart, unchanged length and modification time
  skip comparison, so a same-length rewrite within the file system's timestamp resolution
  can also go undetected. In both cases, the tail continues from its previous read offset,
  and the skipped lines are not recorded.
- **A state directory made with this alpha may not open in a later version.** The storage
  format is not fixed during the alpha, and the daemon refuses a state directory whose journal
  format it does not support. Keep your pipeline program, and deploy it again into a fresh
  state directory. Before upgrading, run `circular edit --state "$STATE" --pipeline "$PIPELINE"`.
  Keep the session's `current.ts`, or the whole `current/` directory when it has scope modules.
  If the daemon does not answer, the session cannot open.

</details>

## Feedback

Open an issue in this repository. To include diagnostics, run `circular bugreport --state "$STATE"` and read the local report before attaching it. It contains versions and a redacted log tail. [Data collected by Circular](DATA.md)
