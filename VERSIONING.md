# Versions and platform

## This is an alpha

Command names and flags, SDK exports, configuration
keys, actor configuration and port names, diagnostic codes, and the formats the daemon
stores can all change from one alpha or beta release to the next.

Today, a corrected name, configuration key or command spelling replaces the old one, and the
old spelling is refused. For example, `journal.retain` and `journal.retain_derived` are
rejected regardless of their values. For `journal.retain`, startup fails with
`ConfigRejected: daemon config <path>: unknown config key journal.retain`.
For `journal.retain_derived`, startup fails with
`ConfigRejected: daemon config <path>: unknown config key journal.retain_derived`.

A state directory made with one alpha version may not open in the next.
Pin the version you built against, and keep your pipeline program, which you can deploy
again into a fresh state directory.

## Installed files

An installation includes two commands, the desktop app and the source tree used to build them.
The tree includes the SDK packages, templates and documentation.

| | |
|---|---|
| `circular-daemon` | the engine |
| `circular` | the command line: a launcher that runs the CLI in the installation's `src/sdk/typescript` on the Node runtime inside `Circular.app` |
| `Circular.app` | the desktop app |

`scripts/install.sh` installs the release identified by the tag in its URL. The installer puts each build
in its own directory, `~/.local/opt/circular/<version>-<commit>/`, and leaves its contents
unchanged after installation. `~/.local/opt/circular/current` selects one of them, and
`~/.local/bin/circular` and `~/Applications/Circular.app` are links through `current`.

To update, run the one-line command of the newer release. It installs that release into its
own directory beside the ones already there, then points `current` and the two links at it.
The older installations stay; the installer lists them and prints the command that removes
one. When the same build is already installed, the installer checks it and selects it
instead of building it again. The installer does not open or change a state directory, and
does not start, stop or register a daemon: a daemon that is already running keeps running
the version it started with.

Check the installed versions with these commands.

```sh
STATE="<dir>"
circular --version
circular version --state "$STATE"
"$HOME/.local/opt/circular/current/bin/circular-daemon" --version
```

`circular version` prints the CLI version and build commit. Add `--state <dir>` to check
the installed daemon executable as well. The running daemon
has no query that reports its version.

## Platform

macOS on Apple Silicon. The daemon's location rules, its logging paths, and the LaunchAgent
registration are macOS-specific, and the desktop UI is built for that platform. The
installed `circular` command runs on the Node runtime inside `Circular.app`, so it needs no
Node of its own. Node.js 22.12 or newer must be on your `PATH` for the installer; it does not
install Node. The SDK package declares Node.js 22 or newer for programs you run yourself.

## Experimental and unsupported parts

Some published parts are experimental or not supported in this alpha. The reference pages
identify these features. The README’s *Known issues* section describes current problems and
workarounds.
