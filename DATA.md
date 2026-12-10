# What Circular stores, and what leaves your machine

The daemon, app and CLI send no
telemetry. Pipelines can contact the network when you configure them to do so.

## 1. Where your data lives

The **state directory** holds daemon state and pipeline data. One daemon holds one state
directory; operating logs and bug reports may be stored elsewhere. Each top-level pipeline has
its own directory, `<state>/pipelines/<ProjectId hex>/` (written `<pipeline>/` below). When the
daemon first starts with a new state directory, it creates the first pipeline. Use
`circular pipeline create --state <dir>` to create another. If the state directory contains a journal at `<state>/journal.sqlite3`, it
uses the layout from an earlier build. The daemon refuses to start and leaves the directory
untouched.

| Inside `<state>` | What it is |
|---|---|
| `daemon.sock` | the local socket the UI and CLI connect to |
| `config.toml` | optional daemon operating limits and `[agent]` bindings (`harnesses`, `terminals` and `harness_path`) |
| `secrets/` | mode-0600 secret files read on demand by `request` secret headers, `webhook` `bearer_secret`, and `notify` `webhook_secret` |
| `harnesses/<name>` | the `circular` home of harness `<name>`, when its binding selects it (`--setting home=circular`): the home that harness logs in to, or with an account pool the pool's shared home. Binding creates it with mode 0700 when it is missing, and a turn creates it again if it is gone (`reference/actors/agent.md`) |
| `pipelines/` | one directory per pipeline, named by its ProjectId as 64 lowercase hex digits. Any other entry is named once in the daemon log and not read |
| `<pipeline>/journal.sqlite3` | the pipeline’s journal, which records the arrivals used to reconstruct state and replay its history |
| `<pipeline>/diagnostics.log` | the pipeline's diagnostics, one line per fact, each beginning `pipeline <ProjectId hex>: `: effect retries, recovery and restore lines, the webhook listener's address, the shutdown record, and the stderr of the agent harness programs its actors start (a terminal-mode session's stderr stays on its terminal). The daemon's own lines go to its log or stderr instead. When the pipeline fails after this file opens, the reason is here and the daemon log gets one line, `pipeline <ProjectId hex>: failed; the reason is in <this file>`. If a pipeline fails to open, `circular pipeline list` shows the failure in its row. This does not stop any other standing pipeline. If the daemon can’t read the pipeline’s identity, the row lists the directory as `site`. The daemon writes the reason to its log with the prefix `site <name>: `. When this file cannot be opened, the pipeline's lines stay in the daemon log. |
| `<pipeline>/agent-contacts.log` | local harness contact markers: whether a provider session was present, or the invocation ordinal for the reference test executor; it does not contain prompt or response bodies |
| `<pipeline>/otlp-source/<stream>/<actor>/otlp-custody.jsonl` | the OTLP receiver’s custody log, including accepted scrubbed fragments waiting for delivery and their disposition; the directory is specific to the receiving actor |
| `<pipeline>/workspace/` | the working directory of the programs that pipeline starts. Each agent harness turn runs in its node's own folder here, or starts in the agent's `working_folder` when its config names one. The harness may write in that node folder, in the named working folder, and in the login and session paths the harness declares (`reference/actors/agent.md`). A `tool_executor` `spawn` child runs inside an OS boundary that permits writes in `workspace/` and that actor's `FsWrite` roots, while closing daemon state, host secret paths and other nodes' folders. A `file` actor or `tool_executor` file tool needs a grant for the paths it uses. It can read or write only absolute paths under the `roots` in its declaration. |
| `edit/<timestamp>/` | an edit session's `proposal.ts` and the current program read from the daemon (`current.ts`, or `current/` with scope modules) |
| `<pipeline>/cache/actors/<stream>/<hash>.ckpt` | one file per actor: a cache of that actor's state at a turn boundary, used only to shorten restart. The format is internal. Only the daemon’s restart process reads the cache. Queries and SDK calls do not return it. When a file is missing, damaged or does not match the actor's recorded arrivals, the daemon replays that actor from its recorded arrivals instead and writes a `checkpoint_cache_miss` line with a reason to `diagnostics.log`. After the `cache/` directory is deleted, the next restart replays each actor from its recorded arrivals. |

The state directory must be below your home directory, owned by you, with mode 0700. The
daemon refuses to open one that grants access to anyone else, and tells you the fix.

Daemon logs are outside the state directory: `~/Library/Logs/Circular/`.
`circular daemon logs --state <dir>` tails the daemon log for that state directory. A daemon you started by
hand in the foreground logs to stderr instead. A pipeline's own diagnostics are in
`<state>/pipelines/<ProjectId hex>/diagnostics.log`; the table above says when some of them stay in
the daemon log.

`circular bugreport --state <dir>` writes one local file holding the doctor rows, the
platform, the versions and installation paths, the state directory's path with a file count
and byte total per directory inside it, and a redacted tail of that operating log. It keeps
the daemon's data apart from a pipeline's: the daemon's process id, its `daemon.health` and its
`pipeline.roots` list, then, only when you name a pipeline with `--pipeline <hex>`, that
pipeline's `pipeline.health`, `pipeline.records` and a redacted tail of its lines in `diagnostics.log`.
With `measured: true`, `counted` is the number of journal records on the first page (up to 4,096)
and `complete` is true if that page is the last. With `measured: false`, `diagnostic` gives the reason.
Without `--pipeline` it collects no
pipeline's records or diagnostics. The report contains neither journal contents nor
`config.toml`. It stays on your machine unless you share it. Review the file before attaching it. Redaction looks for known secret formats and can
miss others.

These diagnostic commands upload nothing. Local diagnostics also read state metadata
and operating logs.

## 2. Installation and local connections

Circular requires no account or sign-in. The daemon uses a local control socket; configured
webhook and OTLP receivers open loopback TCP listeners. The CLI talks to the control socket.

Release installation contacts GitHub for the daemon asset, checksum and source. The
installer downloads or builds assets, installs dependencies and Electron as needed, and
checks the daemon and CLI versions.

## 3. What a pipeline you author can send

The actor declaration and its bindings determine which destinations it can reach.

| Actor | Where it can reach | What bounds it |
|---|---|---|
| `request` | the HTTP host declared by its own `url` or `capabilities.HttpFetch.hosts` | When `url` is a literal, the actor authorizes that URL's authority (`host` or `host:port`), or the `host`, `host:port` and `host:*` entries listed in `capabilities.HttpFetch.hosts` (which must include a literal `url` at commit). When `url` comes from a `ref(...)`, `capabilities.HttpFetch.hosts` lists the allowed authorities. Plain `http://` is restricted to loopback hosts; external hosts require `https://`. Methods are lowercase `"get"` and `"post"`. |
| `notify` | the local `program`, `webhook_url`, or `webhook_secret` URL declared on the actor | Exactly one of `program`, `webhook_url` or `webhook_secret` is declared on the actor. `notify.http_timeout_secs` defaults to 20 seconds; the daemon logs the default when it uses it. A notifier `program` receives the title as its first argument and the body as its second, with empty stdin, inside the OS process boundary. |
| `agent` | destinations allowed by its harness adapter | Install the CLI and sign in to it separately. Its harness turn runs inside the adapter's execution boundary: direct external network access is blocked and the local proxy permits only the adapter's declared destinations. A login or a custom provider setting does not add a destination to that list. |
| PTY agent with a bound terminal | the destinations in the terminal declaration’s `[boundary] egress` list | The terminal program has its own execution boundary. The daemon resolves any port settings when it binds the terminal. |
| `tool_executor` with `effect: "spawn"` | the absolute executable paths declared on the actor, and the destinations its `ProcessSpawn` grant lists in `egress` | Absolute program paths declared in `tools.<name>.program`. The child process inherits neither `HOME` nor `PATH`. Its OS boundary blocks direct socket connections and closes Unix socket connections, including daemon state sockets. The child receives a local proxy in `HTTP_PROXY` and `HTTPS_PROXY`. The proxy admits only the destinations in `capabilities.ProcessSpawn.egress` (`host`, `host:port` or `host:*`; port 443 when omitted), and without `egress` it admits none. A connection that bypasses the proxy is blocked by the OS boundary and fails in the program. When a `tool_executor` call succeeds, the proxy's refusals are listed in the result's `egress_denied`. When the call fails after the program started (for example, its deadline passes), the recorded settlement carries the full failure and `failure_progress`, including the `boundary_denied` entries. When the settlement body is readable, these entries are available through `actor.events`, `arrival.scan` and `records.actor_event`, and in the **Journal & Replay** window. Platforms without this OS boundary refuse the spawn with `parameter_denied` (`process_spawn`). |

## 4. How a pipeline receives input

| Path | What bounds it |
|---|---|
| the `webhook` source | a loopback-only HTTP `POST` listener declared by a `webhook` actor (`listen`, optional `path`, and optional `bearer_secret`). Bodies over 1 MiB receive `413`. |
| the `otlp` source | a localhost-only OTLP/HTTP JSON receiver, on a port an authored pipeline names. |
| `file` (`mode: "tail"`) | tails files matching a declaration's `path`, under roots that declaration lists. With `capabilities.FsRead.approval: "required"` the first read waits for you to approve it. |

A `webhook` actor binds its loopback listener when the actor activates and replaces it in
place when its configuration changes. If the address is already in use, only that actor
records `activation_failed` (`source.listen_rejected`) while the pipeline and other actors
remain standing. Accepted `POST` requests at the configured `path` return `202`; other paths
return `404` and other methods return `405`. While paused, the listener returns `503` with a
`Retry-After` header.

## 5. Harness settings Circular may modify

For a `claude` agent turn, the daemon sets `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` in
that turn's environment. `circular edit` writes its session files under `<state>/edit/`.

A harness binding (`circular harness bind`/`unbind`, or a **Bind** button in the app) changes
one entry of `<state>/config.toml` `[agent] harnesses`: the daemon rewrites or removes that
name's entry and leaves the file's other lines and comments as they were. When the binding
selects a harness's `circular` home, the daemon creates that home, `<state>/harnesses/<name>`,
with mode 0700 before it saves the entry, if the home is missing; if it cannot create it,
nothing is saved. With an account pool that home is the pool's shared home, and the pipeline
creates the shared session directories and the session links. A binding that keeps the `user`
home creates nothing when it is saved; with an account pool, the pipeline still creates that
home if it is missing, the shared session directories under it, and the session links when it
applies the binding.
A binding does not touch the agent CLI's own settings, and the journal records nothing of it.

The optional `[agent]` key `harness_path` stores the login shell’s `PATH` as a single string,
exactly as the shell returned it. First-run **Start** and the harness list’s **Refresh** in setup
or **File ▸ Project Settings…** ask the daemon to read it. From a terminal, run
`circular harness path --state "$STATE"`. With `--json`, success returns `{state, changed}`.
The SDK spelling is `setAgentHarness(session, { harnessPath: { budgetMs } })`.
If the shell read fails, the daemon returns `HarnessPathReadFailed` (6413) and leaves the key as it was.
First-run **Start** continues with discovery, deployment and binding after that refusal.
**File ▸ Project Settings…** shows the reason and cause, and the pipeline line at the bottom left
of the canvas shows the reason until **Refresh** there reads the path successfully.

For each new harness process it starts for a turn, session or sign-in check, the daemon sets
`PATH` to the saved value when present. Discovery checks the declared candidates first, then
looks for their filenames in the absolute directories of the saved path from left to right.
`circular harness list --state "$STATE"` shows **Harness PATH** above the table. Its JSON
output includes `harness_path` as a string or `null`.

### Terminal bindings

For a PTY agent with a named terminal, `circular terminal bind` saves one entry in
the `[agent]` table’s `terminals` array. Each entry is an inline table with `name`,
`program` (an absolute executable path) and `declaration` (the TOML text from the
first bind or its replacement). Settings supplied with `--setting` are string fields
in that same entry. Unbinding removes the entry and leaves the terminal’s directory
at `<state>/terminals/<name>/`.

For example, a terminal that accepts a `--port` argument could use this `relay.toml`.
Its `name` matches the name passed to `circular terminal bind`.

```toml
name = "relay"
args = ["--port", "{settings.port}"]

[settings]
port = { text = "4321" }

[boundary]
egress = ["127.0.0.1:{settings.port}"]
```

With this declaration, `--setting port=4322` changes both the program argument and the
allowed destination to use port 4322. For the binding commands, see the
[Quickstart](QUICKSTART.md#bind-a-terminal-for-a-pty-agent).

## 6. Secrets

Secrets live as mode-0600 plain files owned by you in `<state>/secrets/` (mode 0700). No
`[secrets]` entry in `config.toml` is required: `request` secret headers, `webhook`
(`bearer_secret`), and `notify` (`webhook_secret`) all read `<state>/secrets/<name>` on demand
while verifying owner and mode `0600`, so adding or rotating a secret file takes effect without
restarting the daemon.

## 7. Replay and journal storage

- **Replay and effects already sent.** Replay consumes recorded effect outcomes without
  repeating completed effects; it does not undo an HTTP request or notification.
  An actor's own effect settlement appears as an `actor_arrival` in `actor.events`, as an
  `actor_event` in `records`, and in `arrival.scan` for a mount on that actor.
  A readable settlement row carries the full `body`.
  If the daemon cannot read the settlement body, the row keeps its place and carries `body_unreadable: {code, slot}`.
  That row omits `body`, `approval` and `ticket`.
  Other rows on the page and subsequent pages remain available.
  If recovery fails on that body, the actor's `pipeline.health` row reports state `failed` with reason `recovery_refused`.
  Its `detail` matches `body_unreadable`.
  The `code` has the form `<family>.<arm>`.
  The `slot` is a string or `null`.
  For a rejected input, `records.dead_letter.at` contains the same record stamp as
  `dead.letters`. The arrival rows also expose the recorded envelope
  `result`, using the same `[UInt(1)]` or `[UInt(2), reason]` carrier as emissions.
  `envelopeResultReason(row.result)` reads that envelope's failure.
  On a readable settlement, `body.ok` describes the effect's outcome.
  `arrival.scan` includes `actor`, `index`, `observed_at_ms`,
  `at`, `causal_parents` and optional `port`, `edge`, `occasion`, `approval` or
  `ticket`, alongside its existing export `role`, origin `kind` and external-origin
  bytes or null in `origin`.
- **Recorded and received values.** A scan of a root mount with `arrival.scan` shows the
  recorded input before the wire’s steps. The `tap` transcript and `notify` view show
  the values the inlet passed. On the floating canvas, a window can also show a failure
  beside its name when its view has observed one.
- **Journal storage.** The journal keeps every record the pipeline wrote.
  The journal grows with the pipeline's input; nothing is deleted automatically.
  There is no command that deletes records.
- **Journal ceilings are alarms, not quotas.** The three `runtime_arrivals` values are
  ceilings you choose. When the journal crosses one, no input is refused and the pipeline
  keeps running; that pipeline's `pipeline.health` reports the crossing as `anchor.journal.ceiling` (a
  `journal.<ceiling>_exceeded` code) and the current sizes as `anchor.journal.usage`.
