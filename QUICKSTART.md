# Circular — Quickstart (macOS)

Circular uses two processes. The `circular-daemon` engine runs locally for your account and
manages one *state directory*. The desktop app, `Circular.app`, connects to it. If no daemon
responds, **File → Start Daemon** starts one through the `circular` command. The daemon
is its own background process: quitting the app leaves it running, and reopening the app
attaches again.
You can build a pipeline in the UI or deploy one with the TypeScript SDK. Circular records its
activity so you can watch it live or replay it. The arrivals the app shows live are read
from that record. When the app attaches again, including after a daemon restart, it reads them
from the journal again, not from what it last drew. The daemon and the app run on your machine.
Circular requires no account or API key.

## Choose an installation method

**Lane A uses the one-line installer for the alpha release.** Contributors can use lane B to build
the same binaries from a source checkout. Step 1 differs by lane. Both paths set `$BIN` and define the `circular` shell function.
Step 2 sets `$TPL` to the template directory shown below.

| | **Lane A — one-line installer (alpha)** | **Lane B — build from source (contributors)** |
|---|---|---|
| you have | Circular installed by `install.sh`, with `$PREFIX` = `~/.local/opt/circular/current` | this checkout and a Rust toolchain |
| `$BIN` | `$PREFIX/bin` | `$PWD/target/debug` |
| `circular` (a shell function) | runs `$PREFIX/bin/circular` | runs `node $PWD/sdk/typescript/circular.mjs` |
| `$TPL` | `$PREFIX/src/sdk/typescript/templates/<name>` | `$PWD/sdk/typescript/templates/<name>` |

`circular` is a shell function so that lane B's two-word command works the same in bash and
zsh. Define it again in each new terminal. In steps 2 through 8, a command that differs by
lane is marked with its lane.

The installation includes the release source at `$PREFIX/src`. If you used lane A, you can read
the documents listed here without a separate checkout.

| In an installation | What it is |
|---|---|
| `$PREFIX/src/QUICKSTART.md`, `$PREFIX/src/README.md`, `$PREFIX/src/reference/` | this file and the rest of the public documents |
| `$PREFIX/share/circular/docs/pages/**.md`, listed by `$PREFIX/share/circular/docs/index.json` | a copy of the public reference pages, packaged with the daemon |
| `$TPL/README.md`, one per shipped template | a runnable end-to-end walkthrough, written for both lanes |

The installer also ships two skills under `$PREFIX/src/skills/`. The short `circular` skill
shows an agent how to find and edit a pipeline. `circular-authoring` is the longer SDK guide.
For a Claude Code session outside Circular, copy the `circular` directory into your user
skills directory. Circular adds the local paths to `AGENTS.md` and `reference/` to the copy
it gives its `claude`, `codex`, `agy` and `opencode` sessions (§3). You can find the originals in
`$PREFIX/src/skills/circular/SKILL.md` and `$PREFIX/src/skills/circular-authoring/SKILL.md`.

The daemon lists 27 actor types in `actor.catalog`. Each has a page in `reference/actors/`.

## Prerequisites

Both lanes:

- macOS on Apple Silicon.
- Node.js 22.12.0 or newer, with npm, on `PATH`. The installer uses Node.js to build the CLI
  and the app. You also need it for lane B and to run SDK programs yourself. The installed `circular`
  command does not need Node on `PATH`. The installer does not install Node.
- The Xcode command-line tools (`xcode-select --install`).

You can install Circular without an agent CLI. When you use a CLI harness, install
its executable, sign in and bind it in Circular (§4). `agy` and `opencode` are installed with their own official installers. For example, sign in to
`claude` with `claude auth login` or to `codex` with `codex login`.

Lane B also needs the following. Lane A also needs Rust if no prebuilt daemon is available for
your Mac. The installer tells you when it needs to build the daemon.

- Rust stable, 1.95 or newer (`rustup update stable`).
- The SDK's workspace dependencies, once: `(cd sdk/typescript && npm install)`.

## 1. Get the binaries

### Lane A — install with one line

```sh
curl -fsSL https://raw.githubusercontent.com/mconcat/circular/v0.1.0-alpha.2/scripts/install.sh | sh
PREFIX="$HOME/.local/opt/circular/current"
BIN="$PREFIX/bin"
circular() { "$PREFIX/bin/circular" "$@"; }
```

The command installs release `v0.1.0-alpha.2` and nothing else: that release's prebuilt
daemon, and the `circular` CLI and `Circular.app` built from that release's source with your
Node.js. It prints one line per step, and the output of the build tools goes to
`~/.local/opt/circular/install.log`. On failure, the installer prints `install: <REASON>: …`
and tells you what to do. If a build fails, it also shows the end of the log.

It installs into `~/.local/opt/circular/<version>-<commit>/`, selects that installation as
`~/.local/opt/circular/current` — the `$PREFIX` above — and links the command to
`~/.local/bin/circular` and the app to `~/Applications/Circular.app`. The installer opens no
state directory and starts no daemon. [`scripts/INSTALL.md`](scripts/INSTALL.md) has every
step, path and exit code.

### Lane B — build from source

```sh
cargo build -p engine --bin circular-daemon
BIN="$PWD/target/debug"
SDK="$PWD/sdk/typescript"
circular() { node "$SDK/circular.mjs" "$@"; }
```

These build commands don’t create a `Circular.app` bundle. Start the daemon by hand (§3, last block),
then run the desktop app from its own directory:

```sh
(cd ui/app && npm install && ./node_modules/.bin/install-electron && npm start)
```

At startup, the app reports `CLI_UNAVAILABLE` because the development copy of Electron has no
`circular` executable beside it. Use **File → Reconnect** to attach to the daemon you started for `$HOME/.circular/state`.

In lane B, `circular daemon start --state "$STATE"` looks for `circular-daemon` beside the
CLI command and then on `PATH`; if neither has it, it reports `install.program.circular-daemon`.
Put `target/debug` on `PATH`, or use the manual start in §3.

To install from this checkout the way lane A does:

```sh
scripts/install.sh --source .
```

It installs the committed `HEAD` and builds the daemon with Rust. `scripts/INSTALL.md` shows
how to build the daemon asset first and pass it with `--daemon`.

## 2. The state directory

The daemon keeps its socket, config, secrets, journals and recorded history there. Use an
**absolute** path **under your home directory**, **owned by you**, with mode **0700**. If
`<state>/config.toml` exists, give it no group or other permissions (**0600**). Keep the path
short enough for `<state>/daemon.sock` to fit in 103 bytes. Both binaries check these rules.

```sh
STATE="$HOME/.circular/state"
```

The app opens this same `$HOME/.circular/state` by default.
It creates missing directories with mode 0700.
You can’t switch state directories from the app menus.
A launch script can select another state directory with `--state` and a separate `--user-data-dir` (§3).
In lane B, starting the daemon for the default state directory from the app reports `CLI_UNAVAILABLE`.

For a manual start, create it with `mkdir -p -m 700 "$STATE"`.
An existing directory's mode is left as it is.
A wrong mode is reported with the fix (`chmod 700 "$STATE"`).

`<state>/config.toml` is optional and is read when the daemon boots; restart the daemon after
editing operating limits there. A fresh state directory needs no `config.toml`: `request`
actors derive allowed HTTP hosts from their own `url` and optional `capabilities.HttpFetch.hosts`,
`tool_executor` actors authorize their own declared programs, `webhook` actors bind
their own loopback ports, and `notify` actors declare their own program or webhook destination.

For the keys below, the daemon starts on the defaults shown. Setting a key in `config.toml`
overrides only that key’s default. The daemon logs each default in force, for example
`circular-daemon: config default used: process.deadline_secs=1800`. The
`daemon.config_defaults` row of `circular doctor` shows the defaults in force for the integer
keys the document does not set. The default for `effects.retry_delays` is only in the
operating log, as `circular-daemon: config default used: effects.retry_delays=[…]`.

| Key | Default |
|---|---|
| `process.max_concurrent` | `8` |
| `process.deadline_secs` | `1800` |
| `notify.http_timeout_secs` | `20` |
| `runtime_arrivals.arrivals_max_mib` | `256` |
| `runtime_arrivals.arrivals_max_records` | `500000` |
| `runtime_arrivals.total_max_mib` | `2048` |
| `effects.retry_delays` | `[1000, 1000, 1000, 5000, 5000, 5000, 15000, 15000, 15000]` |

Crossing any of the three `runtime_arrivals` thresholds raises an alarm without rejecting input. Each pipeline reports the crossing under `anchor.journal` in `pipeline.health`. `effects.retry_delays`
lists the waits in milliseconds before retrying a `request` or `notify` call that failed before
reaching its destination or received a `429` or `503` response. Set it to `[]` to turn retries
off. The [`request`](reference/actors/request.md) and [`notify`](reference/actors/notify.md)
pages list the failures that qualify. For the six integer values, `0`, a negative number or a
non-integer is refused with `ConfigRejected: daemon config <path>: <key> …`, and the daemon
exits. `queue_capacity`, in the `[process]` table, is optional: a positive integer limiting
requests waiting for a process slot. Without it, waiting requests are bounded per actor by that
effect executor's capacity.

Set `$TPL` for the template walkthrough in step 5:

Lane A — installation:

```sh
TPL="$PREFIX/src/sdk/typescript/templates/incident-autopilot"
```

Lane B — source checkout, from the repository root:

```sh
TPL="$PWD/sdk/typescript/templates/incident-autopilot"
```

Create the state directory if you are starting the daemon from the terminal:

```sh
mkdir -p -m 700 "$STATE"
```

## 3. Launch

Lane A — installation:

```sh
open "$BIN/Circular.app"
```

Lane B — source checkout, after starting the daemon as described below:

```sh
(cd ui/app && npm start)
```

The app opens the floating canvas for `$HOME/.circular/state`.
If you used lane A, you can also open `Circular.app` from Finder.
At launch and when you choose **Start daemon**, the app runs
`circular daemon start --state "$HOME/.circular/state"` using the `circular` executable beside
it. The app then connects to the daemon for that state directory.
That command starts `circular-daemon` in the background only if no daemon responds for that state directory.

When you open a root with no authored commit in any project, the floating canvas shows setup.
In **Harness**, choose the harness for the central agent. Each agent you add can use a different one.
Rows without a program are disabled. If the list shows **No harness programs found**,
use **Choose…** to pick an executable. If its version is unsupported, **Start** is disabled.
Run the update command shown for the harness when available and press **Refresh** to check
the installed version again, or use **Choose…** to select a compatible executable.
If the check reports **Not signed in**, choose **Next** to open **Sign-in**. Run the
displayed **Sign-in command** in your terminal, if available, then press **Refresh** and **Start**.
Otherwise, press **Start** on **Harness**. Setup shows a step count only when it includes **Sign-in**.
If you select a detected opencode program, **Harness** shows its sign-in command, `opencode auth login`.
For agy, run `agy` without arguments to choose how to sign in.

**Start** runs these public commands in order for the selected state and pipeline.

1. `circular harness path --state "$STATE" --json` saves the login shell’s `PATH`.
2. `circular harness list --state "$STATE" --json` reads the saved bindings and looks for programs.
3. `circular harness bind <name> --program <path> --state "$STATE" --json` binds eligible programs found for unbound harnesses. If you used **Choose…** to select a different executable for a bound harness, this step replaces its saved path. Automatic discovery keeps existing bindings and skips unsupported candidates for other harnesses.
4. `circular template deploy terminal-agent --state "$STATE" --pipeline "$PIPELINE" --if-unauthored --harness <name>` deploys the central agent with the chosen harness.
5. `circular template deploy getting-started --state "$STATE" --pipeline "$PIPELINE"` adds the **Getting started** note to the left of the agent.

The **Activity** window to the right shows the agent’s `record` output. Setup opens **Keyboard shortcuts**
once when it succeeds. Press **?** to reopen it. To change a harness program or its home later,
open **File ▸ Project Settings…**.

Tell the agent what you'd like to build. With Codex or pi, **Start** opens the interactive terminal on the agent card.
For a guided project, say **Start the tutorial** in your own language. The tour needs an agent
with instructions and Edit access; the starting pi agent has Edit on its terminal, but takes no `instructions` about the tutorial.
Before starting the full tour, bind a signed-in Claude Code executable (§4). The central
agent can use a different harness. In Act 2, Coder needs `harness: "claude"`, `transport: "pty"`,
the shop directory as its absolute `working_folder`, and `approval: "required"` so you can
review file changes. You can try the Act 1 monitor without Claude.

Deployment starts a small Node.js shop in the background at
`http://127.0.0.1:18770` and keeps its editable source in `~/.local/share/circular-shop/shop.mjs`.
The shop server reloads that module on the next request and executes it with your user account’s
permissions, outside Coder’s process boundary. Review changes to the module before approving a save.

The agent proposes a monitor that fetches the product list every two seconds. Review **Added access**
for the shop before approving. **Allow future edits within this actor’s rights** is optional.
When readings appear in **Product log**, draw a wire to **Response time (ms)**. Use the wire’s **+**
to add a `map` with `event.took_ms`. A fresh shop takes about a second to list ten products.

Ask **Coder** to find and fix the delay. The monitor picks up the change on the next request.
Then four QA agents check the list, two product lookups and a checkout. Connect **QA reports**
to Coder’s **turn** inlet with a `filter` for `string(event).contains('FAIL')`. Failed checks reach
Coder, and Coder’s reply triggers another round. You can follow each repair in the same windows.

The shop adapts products, routes and defects from OpenTelemetry Astronomy Shop.
See the [source credits](sdk/typescript/templates/getting-started/shop/NOTICE.md),
[license](sdk/typescript/templates/getting-started/shop/LICENSE) and
[shop reference](sdk/typescript/templates/getting-started/GUIDE.md#shop-reference).

If the login shell’s `PATH` cannot be read, **Start** continues with discovery, binding and deployment.
Open **File ▸ Project Settings…** to see the reason and cause. The reason also appears on the pipeline
line at the bottom left of the canvas until **Refresh** in Project Settings reads the path successfully.
If a later command fails, the canvas shows the reason and any command details. Press **Start** to retry.
Reopening an authored root shows its current contents, even if you deleted the starting agent.

For a starting agent with Edit, ask for changes in its terminal window if the harness lists `pty`, or in **Draft** below the agent otherwise.
If the harness supports instructions, the agent reads `EDITING.md` and `current.ts` in its node folder before editing.
Its instructions also name the guide and shop folder for anyone who asks for the tour.
Circular gives each `claude`, `codex`, `agy` or `opencode` agent session a copy of the `circular` skill in its node folder, even without agent instructions.
By default, the starting agent's edits wait for your approval (`capabilities.Edit.approval: "required"`).
While an edit waits, the agent's name reads **Waiting for approval** or **Waiting**.
Press the agent's name to open its list.
Each waiting edit is a block headed **Approve this edit?**, with the actors it creates and the
wires it connects.
Hold **Approve** or **Deny** until it fills.
After an approved edit commits, each new top-level actor appears as a window on the canvas.

Lane B has no `circular` beside development Electron.
Its initial start and **Start daemon** report `CLI_UNAVAILABLE`.
Start the daemon by hand as below, then use **File → Reconnect**.
Reconnect only attaches; it does not deploy the starting template.
In lane B, set `PIPELINE` to the target pipeline’s ProjectId. Deploy `terminal-agent` for the
agent and Activity, then `getting-started` for the note.

```sh
circular template deploy terminal-agent --state "$STATE" --pipeline "$PIPELINE"
circular template deploy getting-started --state "$STATE" --pipeline "$PIPELINE"
```

The File menu has **Reconnect**, **Start Daemon**, **Project Settings…** and **Close**.
The View menu has **Toggle Full Screen**.
During setup, **Help → Getting Started** returns focus to the current step.
After setup on the floating canvas, it redeploys `getting-started` to restore
just the opening note and bring it into view.
Without a selected pipeline, it opens this guide.
Quitting the app does **not** stop the daemon.

The floating canvas opens in the light theme by default. To start it in the dark theme,
use `open "$BIN/Circular.app" --args --theme dark` in lane A, or
`(cd ui/app && npm start -- --theme dark)` in lane B.

Use the pipeline selector at the bottom of the canvas to open another pipeline in this state directory.
A script that launches the app with `--state` also names its own profile directory with
`--user-data-dir` and removes that directory after the app has exited; without one the app
prints `PROFILE_REQUIRED` on stderr and exits 1 without opening a window.

For example, quit the app, set `STATE` to the demo state directory and `PROFILE` to a
separate Chromium profile directory, then launch the installed app with
`open "$BIN/Circular.app" --args --state "$STATE" --user-data-dir="$PROFILE"`.

Without a desktop session, start the engine alone and skip to step 5:

```sh
"$BIN/circular-daemon" --state "$STATE"    # logs to stderr; ready once it prints "circular-daemon: serving"
```

## 4. Bind an agent harness

An unbound terminal agent shows **Waiting for binding**.
On the floating canvas, press its name and hold **Bind** in its list (§3).
If it reports `harness_version_unsupported`, update the executable and press **Refresh**
on the actor. Circular checks the programs again and binds a compatible one when found.
**Choose…** lets you select another executable.
The public CLI sends the same binding from a terminal.
The daemon saves the binding under `[agent] harnesses` in `<state>/config.toml`.
Sign in to the CLI itself first. The listing shows the saved program for a bound harness
and the discovered path, if any, for an unbound one. **Login** shows the result of a
separate sign-in check. agy and opencode have no such check. A declared check can write to the CLI’s own login files. Add `--json`
to the list command to see both the bindings and the discovery results.

For `claude`, the daemon checks `~/.local/bin/claude`, `~/.claude/local/claude`,
`/opt/homebrew/bin/claude` and `/usr/local/bin/claude` in order. For `agy`, discovery
checks `~/.local/bin/agy` then the Homebrew bin directories. For `opencode`, it checks
`~/.opencode/bin/opencode`, then `~/.local/bin/opencode`, then the Homebrew bin directories.
For each harness, discovery checks the declared candidates first. If none qualifies and
`[agent] harness_path` is set, the daemon looks for their filenames in the absolute
directories of the saved path from left to right. If discovery misses your installation,
supply its absolute path. The example below uses the bind command for the CLI on your
shell’s `PATH`.

```sh
circular harness list --state "$STATE"     # use the bound name verbatim in agent({ harness })
CLAUDE_PROGRAM="$(command -v claude)"       # installed and logged in separately
circular harness bind claude --program "$CLAUDE_PROGRAM" --state "$STATE"
circular harness bind agy --program "$(command -v agy)" --state "$STATE"
circular harness bind opencode --program "$(command -v opencode)" --state "$STATE"
```

Open **File → Project Settings…** to review the project’s harness bindings.

To remove that binding later:

```sh
circular harness unbind claude --state "$STATE"
```

An agent can be standing before you bind its harness. Its calls wait for a binding, and while
they wait, its `pipeline.health` row shows `waiting` with reason `harness_unbound`.
The daemon holds one set of bindings for all its pipelines: `circular harness list` reads the
saved ones (`daemon.harnesses`), and each pipeline's `agent.harnesses` says whether it applied them.
The [agent reference](reference/actors/agent.md#harness-binding-and-home) covers session
harnesses, `home` settings and logins.

### Bind a terminal for a PTY agent

A PTY agent uses `tty` by default. To use a different terminal, set the agent’s
`terminal` to its binding name. Run `circular terminal list --state "$STATE"` to see
the saved names, executables and allowed destinations.

For example, if your terminal executable is named `relay` and is on your `PATH`,
run the first bind from the directory containing its `relay.toml` declaration.
The file’s `name` must match the binding.

```sh
PROGRAM="$(command -v relay)"
circular terminal bind relay --program "$PROGRAM" --declaration relay.toml --state "$STATE"
```

Later binds can reuse the saved declaration. To remove the binding, run
`circular terminal unbind relay --state "$STATE"`. See the declaration and the settings
saved in [Terminal bindings](DATA.md#terminal-bindings).

### Start and stop the daemon from the command line

```sh
circular daemon start  --state "$STATE"     # detached; logs to ~/Library/Logs/Circular/direct/
circular daemon status --state "$STATE"     # running (a process holds it) vs answering
circular daemon logs   --state "$STATE" -f  # the daemon's operating log, not the arrival journal
circular daemon stop   --state "$STATE"     # SIGTERM, then waits for the process to leave
```

`circular daemon restart --state "$STATE"` stops the daemon and starts it again for the
same directory. To pause just one pipeline, use **Pause** on the canvas or in the SDK.
To start the daemon at login as a LaunchAgent (lane A), see
[`scripts/INSTALL.md`](scripts/INSTALL.md#running-the-daemon-at-login).

## 5. Deploy a pipeline with the SDK

```sh
circular pipeline list --state "$STATE"   # one line per pipeline: ProjectId, execution, lifecycle
```

Choose a ProjectId from the list, or run `circular pipeline create --state "$STATE"` to
create a pipeline and use the ID it prints. Substitute that ID below.

```sh
PIPELINE="<the ProjectId of the pipeline to deploy into, 64 hex characters>"
circular template list
circular template deploy incident-autopilot --state "$STATE" --pipeline "$PIPELINE" \
  --remediator "$TPL/bin/remediate" --verifier "$TPL/bin/verify"
```

Both `template deploy` and `edit` take the target pipeline's ProjectId as `--pipeline <hex>`.

Deployment checks that the two tool programs exist and are executable, then commits the
pipeline. In a new state directory, the pipeline reports lifecycle `standing` even before its first authored commit.
Pausing a pipeline does not change whether it is standing. This lifecycle does not tell you whether a program has been deployed.
Each commit updates that standing pipeline. You don’t need to start it separately.
After **Start** completes in §3, the selected pipeline root contains the `terminal-agent` agent.
The command above adds the `incident-autopilot` container.
Double-click the container, or press **Enter** in its window, to open its child scope. A replicator window lists its cells and offers entry to its template.
`$TPL/README.md` is the full walkthrough for the template, in both lanes.

To name the pipeline, run `circular pipeline rename --state "$STATE" --pipeline "$PIPELINE" "Incident response"`.
Use `--clear` in place of the name to remove it. To retire a pipeline permanently, run
`circular pipeline retire --state "$STATE" --pipeline "$PIPELINE"`. Its records remain readable.

### Edit on the canvas

The canvas shows the actors in the current scope. To move a window, drag its name.
Drag its lower-right corner to resize it. Double-click its name to rename it.
Press Enter or click elsewhere to save, or Esc to cancel. The actor keeps its address,
wires and folder.

**Connect two windows.** Drag from the edge of one window to another. If more than one
port pair is available, choose a pair from the ring. The primary ports come first.
Click the wire to pin its label. If the destination has several inlets, click the inlet
name on the label to move the wire to the next one.

**Edit a wire’s steps.** On the pinned label, choose **+**, pick a step, fill in its
settings and choose **Apply** to append it to the receiving inlet. Click a step to change
its settings and choose **Apply** to save. Option-click the step to remove it. Drag it
closer to a neighboring step’s center than its own and release to move it one place.
In a port or step ring, →, ↓ or Tab moves forward. ←, ↑ or Shift-Tab moves back.
Enter chooses the highlighted item and Esc closes the ring.

**Add an actor.** Double-click empty canvas, drop a wire there, or press Tab or N to open
the actor list at the pointer. An ellipsis (…) beside a type means its draft has required
settings to fill in. For example, choosing an agent opens the window outline and its
settings. Dots mark missing fields. Enter a value and press Enter to submit the draft.
When you add from a wire, the new actor also needs a port for that connection. A choice
with its settings and ports ready submits the edit directly. A field that needs correction
opens in the settings. Other refusals appear where the gesture ended.

**Remove or undo an edit.** Option-click a wire to disconnect it or a window’s name to
remove the actor. Backspace or Delete removes a selected window while its name is visible.
Right-click a name, window rim, wire or empty canvas for its menu. ⌘Z undoes your last
edit and ⇧⌘Z redoes it. Esc cancels a gesture or clears the selection.

**Move around the canvas.** Drag empty canvas or scroll with two fingers to pan. Use the
mouse wheel, or hold Ctrl or ⌘ while scrolling, to zoom around the pointer. With the
canvas focused, press 0 to fit all windows or T to switch between light and dark themes.

**Type in a window.** Click inside a terminal, prompt, form or markdown note, or select it
and press Enter. The window receives your keystrokes and ordinary scrolling over its body.
In a terminal or note, drag across text to select it. Press ⌘Esc to return keyboard focus
to the canvas, or click empty canvas or another window.

Press an actor’s name and choose **Configure** to edit its settings. Choose **Apply** to submit. **View** and **Flags** change its presentation and actor flags.

### Edit with an agent

If the starting agent has Edit, try asking “Every minute, ask an agent for one fact about
the Moon, and show the answers.” Review the proposed edit as in §3. With a one-minute
timer, the first tick is due one minute after it starts. Whether and when an answer arrives depends
on the agent invocation. The `agent` actor remains standing between ticks and continues
the same conversation on each turn. After a daemon restart, the timer recovers its
schedule from its recorded arrivals.

To submit a saved SDK change, use the target pipeline’s ProjectId from the list in step 5.

```sh
circular edit --state "$STATE" --pipeline "$PIPELINE"
```

Write the change in the session’s `proposal.ts`. Use the commands printed by the CLI to
check the proposal and approve it.

If the current program lists a `timer` named `beat`, this change observes its ticks.

```ts
import { beat } from "circular:current";
export let total = beat.out.tick.tap();
total.mount("total", "result");
```

The [authoring guide](AGENTS.md) covers SDK edits, and the [actor reference](reference/README.md)
lists ports and settings. For an example that asks you to approve a rollback, see the
`otel-astronomy` template walkthrough in `sdk/typescript/templates/otel-astronomy/README.md`.

## 6. Feed it, pause and resume

Once the pipeline adopts the edit, its new actors start. Click **Pause** at the bottom
left of the floating canvas to stop consuming new input. Effects in progress can finish.
Click **Resume** to consume their recorded outcomes and new input. While running or paused, hold
**Force pause** to interrupt work in progress. After a force pause, the only button is
**Resume**. The line shows `interrupted N` when the canvas has a count for every actor
involved and the total is greater than zero.

`incident-autopilot` declares a `webhook` source actor listening on `127.0.0.1:32180` at path
`/incidents` and binds its `notify` actor to `$TPL/bin/notify` by default. No `config.toml`
changes or daemon restart are needed. If port `32180` is in use, pass `--listen 127.0.0.1:<port>`
when deploying and use that port below. To require a bearer token, write a mode-0600 file under
`"$STATE/secrets/<name>"` and pass `--bearer-secret <name>`.

```sh
curl -sS -X POST "http://127.0.0.1:32180/incidents" \
  -H "Idempotency-Key: incident-1" \
  --data @"$TPL/sample-incident.json"        # → 202
```

An accepted `POST /incidents` returns `202`. Other paths return `404` and non-`POST` methods
return `405`. While the pipeline or actor is paused, the webhook returns `503` with a
`Retry-After` header. A request body over 1 MiB gets `413`.

After the sample tools finish, enter the container and open **Journal & Replay** to inspect the
verifier’s result at `resolved` (mount `resolved-door`) and the notification arrival at
`escalation-door`. By default `bin/notify` submits the *"Incident resolved"* notice to the
macOS notification center.

## 7. Observe and replay

The floating canvas shows each top-level actor as a window with its view (an agent's terminal,
for example), its name and its health, joined by its wires. Press a window’s name to open or close its list.
The list includes window settings and actions such as a pending approval (**Approve** or **Deny**)
or a harness binding (**Bind** or **Unbind**). Offscreen windows waiting for approval or
binding, marked as failed or holding keyboard focus have a marker at the canvas edge.
A single wait reads **Approval** or **Binding**. Nearby markers group together. Click a
group to select its first window and see its list if it has entries. Windows waiting for
you take precedence over failures.

If observation ends, the bottom-left line shows the reason, the last time observed and
any pause in effect then. Its pipeline controls disappear.

Right-click empty canvas and choose **Journal & Replay**. **Scope events** shows records for this scope. Find the actor and port in the list and open the row for its recorded value. **Rejected** shows rejected records.

A wire holds each value for a moment before the destination receives it;
[how long a wire waits](reference/combinators.md#how-long-a-wire-waits) has the default.

Drag the **Recorded time** slider in the Journal window to inspect a recorded cut. Choose **Return to live** to resume editing.

## 8. Logs, stopping, troubleshooting

`circular doctor --state "$STATE"` is the first thing to run; `circular bugreport --state
"$STATE"` writes one local file with the doctor rows, the versions, the daemon's `daemon.health`
and pipeline list, and a redacted tail of the daemon's log. With `--pipeline "$PIPELINE"` both
also read that pipeline: its actor rows and its diagnostics file, and in the bug report its
`pipeline.health`, the number of journal records on the first page (up to 4,096), whether more
remain, and a redacted tail of that pipeline's diagnostics lines. It uploads nothing — read it before you
attach it anywhere.

- Daemon output for a state directory attached by path, when the app or `circular daemon start`
  started the daemon: `~/Library/Logs/Circular/direct/<hash>.log` (hash of the path;
  `circular daemon logs --state "$STATE"` tails it and `circular daemon status --state "$STATE"`
  names the exact file); managed locations: `~/Library/Logs/Circular/<name>/stdout.log` and
  `stderr.log`. A hand-started `circular-daemon --state "$STATE"` logs to stderr only, so the
  file `status` names does not exist for it.
- A pipeline's own diagnostics are in `"$STATE"/pipelines/<ProjectId hex>/diagnostics.log`, and each line begins with
  `pipeline <ProjectId hex>: `. This file holds what the pipeline's execution writes: effect
  retries, recovery and restore lines, the webhook listener's address, the shutdown record, and
  the stderr of the agent harness programs its actors start (a terminal-mode session's stderr
  stays on its terminal). When the pipeline fails after that file opens, for example on a
  refused authoring state at start, the reason goes to that file and the daemon output gets one
  line: `pipeline <ProjectId hex>: failed; the reason is in <that file>`. The daemon’s log or
  stderr contains its own messages about the build, the state directory it claimed, the active
  config defaults and `serving`. It also reports rejected arguments, state directories and
  `config.toml` there. If a pipeline fails to open, `circular pipeline list` shows the failure in its row. This does not stop any other standing pipeline. If the
  daemon can’t read the pipeline’s identity, the row lists its directory as `site`. The daemon
  writes the reason to its output with the prefix `site <name>: `. If `diagnostics.log` can’t be opened, the
  pipeline’s messages go to the daemon output with the prefix `pipeline <ProjectId hex>: `.
- Stop the daemon with `circular daemon stop --state "$STATE"`. It signals the process holding
  the claim file in the state directory and waits for it to exit. You can also use
  `pkill -TERM -f "circular-daemon --state $STATE"`. SIGTERM/SIGINT end
  this daemon instance only: it stops accepting, records the restart boundary and releases
  the endpoint and claim — it does **not** pause the pipeline. Paused pipelines remain
  paused. Pipelines whose recorded intent is *Running* resume when you restart the daemon with
  the same `$STATE`. A restart is an ordinary record in the pipeline's history, not a new start.
- `owner-local state directory mode 0o755 must be exactly 0o700 with no special bits` →
  `chmod 700 "$STATE"`.
- `daemon config <path> has mode 0644. Remove all group and other permissions.` →
  `chmod 600 "$STATE/config.toml"`.
- Exit code 4 from a hand-started daemon means the claim for `$STATE` is held or its socket is already live.
- Exit code 4 from `circular template deploy` can mean the daemon did not respond or the
  commit outcome is unknown. If the CLI reports a CommitId, look for it in the authoring-commits feed.
- Exit code 4 from `circular harness bind` or `unbind` means the CLI could not confirm the
  requested change in `daemon.harnesses`. Check the saved value with `circular harness list --state "$STATE"`.
  You can repeat the same command.
- `install: <REASON>: …` → the line says what to do; `scripts/INSTALL.md` lists every reason
  and exit code. A failed build also shows the end of `~/.local/opt/circular/install.log`,
  which holds its whole output.
