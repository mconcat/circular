# Contributing

Issues and pull requests are both welcome; open an issue first when the change touches
the execution model described in [AGENTS.md](AGENTS.md).

This page is for changing Circular itself. To build a pipeline with Circular, use
[AGENTS.md](AGENTS.md) and [QUICKSTART.md](QUICKSTART.md). You can skip this contributor guide.

## Build it

```sh
cargo build -p engine --bin circular-daemon
(cd sdk/typescript && npm install)
```

You need Rust stable 1.95 or newer (the workspace uses edition 2024), Node.js 22.12 or newer
with npm 10, the Xcode command-line tools, and Python 3.9 or newer. The binaries land in `target/debug`,
and the CLI runs as `node sdk/typescript/circular.mjs`. There is no `cargo install` path.

`scripts/install.sh --source .` installs your checkout's committed `HEAD` the way the one-line
installer installs a release (`scripts/INSTALL.md`). Use `python3 scripts/build-artifact.py` to
build the daemon asset for a release. The `python3` supplied with macOS can run the script.

## Run the tests

```sh
cargo test                                  # engine and protocol
(cd sdk/typescript && npm test)             # SDK, CLI, templates
(cd sdk/typescript && npm run check:types)  # SDK type check
(cd ui/app && npm ci && npm test)           # desktop app tests
```

The desktop app's browser tests in `ui/app` run in headless Google Chrome.

Daemon and socket tests need permission to open Unix sockets. Some desktop tests also need
a signed-in desktop session.

## Requirements for changes to Circular

Changes must meet these requirements even if all tests pass.

- **Each actor holds only its own declaration, its own state and the senders for its outgoing wires.** It does not open a shared structure to decide where a message
  goes. A table that every actor consults violates this rule.
- **Actors run independently.** There is no central loop that calls each
  actor in turn. Each actor runs as a task.
- **There is one source of truth, and it is the journal.** Do not maintain the same fact in a
  separate serialized graph, cached index or editable UI copy.
- **There is one authoring surface.** The canvas and the SDK emit the same change verbs. A
  command that only the UI can send breaks the round trip between a human editing and an
  agent editing.
- **No vendor specifics in the engine.** There is no primitive named after a particular
  agent CLI. Put vendor-specific details in configuration and in the pipelines that use it.
  Keep engine primitives generic.
- **Nothing is silent.** A discard, a refusal, a downgrade, a normalization — each is a
  value and each is observable. Report failures as failures.
- **No environment variables select product behavior.** Use command arguments, the application
  configuration or the actor’s configuration to set options.

## Changing something published

The public interface includes the wire protocol, recorded formats, configuration schema, public
SDK names, and command names and flags. Changing one is not a
refactor — it changes what an existing user's pipeline means.

Circular is an alpha. During the alpha, a corrected format or spelling replaces the old one. Circular rejects the old form. For example, `journal.retain` and `journal.retain_derived` are rejected regardless
of their values. For `journal.retain`, startup fails with
`ConfigRejected: daemon config <path>: unknown config key journal.retain`.
For `journal.retain_derived`, startup fails with
`ConfigRejected: daemon config <path>: unknown config key journal.retain_derived`.

That includes the formats the daemon stores: a state
directory made with one alpha version may not open in the next (see
[VERSIONING.md](VERSIONING.md)).

## In a pull request

Describe the change and the user-visible action you took to verify it. A test name alone is
insufficient. Exercise engine and SDK changes end to end.
