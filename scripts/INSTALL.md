# The installer

## One line

```sh
curl -fsSL https://raw.githubusercontent.com/mconcat/circular/v0.1.0-alpha.2/scripts/install.sh | sh
```

The command selects a specific release tag. At the top of `install.sh`, `CIRCULAR_TAG` identifies the tag and `CIRCULAR_REPO` identifies the repository. The installer builds its release URLs from those two values.
It does not look up the latest release on GitHub. The installer builds Circular on your Mac and
installs it for your user. Only the daemon comes prebuilt, from the release. Everything else is
that release's source tree, which the installation keeps: the `circular` CLI runs from its
`sdk/typescript` after `npm ci` there with the Node.js you already have, and `Circular.app` is
built from its `ui/app`.

The release has no publisher signature. The prebuilt daemon carries its linker's ad-hoc
signature. Before selecting the installation, the installer checks the app executable
and verifies that the installed daemon and CLI identify the selected version and source commit with `--version`.

## What it needs

| What | Why |
|---|---|
| macOS on Apple Silicon | the daemon's location rules and logs are macOS-specific; Intel Macs are refused |
| Node.js 22.12 or newer, with npm | installs the CLI's dependencies and builds the app; the installed `circular` command then runs on the Node runtime inside `Circular.app`, so it works without Node on `PATH` |
| the Xcode command-line tools (`xcode-select --install`) | `git`, to fetch the source |
| network access | GitHub (the release and its source), the npm registry, and Electron's download |
| Rust (<https://rustup.rs>), only sometimes | when the release's prebuilt daemon cannot be downloaded, has no checksum or does not run on your Mac, the installer builds the daemon from the same source; without Rust it stops and says so |

Install these prerequisites separately.

## What it does

The first line shows which installation method is in use. Each step prints one line that starts with `==>`.
What the build tools print — npm, Electron's download, electron-builder and cargo — goes to
`~/.local/opt/circular/install.log` instead of the screen, together with the facts each step
found (versions, the asset's SHA-256, the commit). The log is written only when a new
installation is built, and each such run replaces it. When a build tool fails, the installer
shows the last 20 lines that its step wrote to the log, then a `BUILD_FAILED` line that names
the step and the log.

1. Checks the Mac, Node.js and the Xcode command-line tools.
2. Checks that the places it writes are free (below). If one of those paths contains a file the installer did not create, installation stops before the download.
3. Downloads its tag's daemon asset,
   `releases/download/<tag>/circular-daemon-aarch64-apple-darwin.tar.gz`, and the asset's
   `.sha256`. It checks the SHA-256 and runs `circular-daemon --version` once. Installation stops if the SHA-256 checksum does not match. When the asset cannot be downloaded, its `.sha256` cannot be downloaded,
   or the daemon does not run, it prints that reason as an `install: <REASON>: …` line (the
   table below), shows what a daemon that did not run printed, and builds the daemon from
   source instead.
4. Clones its tag's source (`git clone --depth 1 --branch <tag>`) into a temporary directory.
   The daemon asset must have been built from exactly the tag's commit, from a clean tree;
   otherwise it stops with `ASSET_SOURCE_MISMATCH`.
5. If this commit is already installed, it selects that installation and stops here.
   Otherwise it moves the source tree into a new installation, as `src/`, and builds there.
   When there is no usable prebuilt daemon, it builds one with `scripts/build-artifact.py`
   and then removes the build's `target/`. A failed build keeps cargo's whole output in
   `install.log`, with the build's errors last.
6. Runs `npm ci` in `src/sdk/typescript` and writes its `build-info.json` (the commit
   `circular --version` prints). The CLI runs from there, so it reads the public documents —
   `QUICKSTART.md`, `reference/actors/` and the rest — in the same source tree.
7. Builds the app: `npm ci` in `src/ui/app`, downloads Electron, and runs
   `npm run dist -- --dir` (electron-builder, no signing identity). `Circular.app` goes to
   `bin/`; the app's build tools (`ui/app/node_modules`) and the clone's `.git` are removed.
   `bin/circular` is the launcher (`scripts/circular-launcher.sh`).
8. Checks the installed files and compares `circular-daemon --version` with the build
   identity in `self.json`. With the `PATH` of a Finder or Dock launch, it checks that
   `circular --version` reports the same package version and the selected source commit.
   An existing installation must pass the same checks before it can be selected.
9. Prepares the command, app and `current` links and their previous targets in temporary
   directories beside each link. Moves the new installation into place, replaces the command
   and app links, and switches `current` last. If placement or a link update fails, it restores
   the links it changed and removes the image it just placed. If the installation already existed before you ran the command, the installer keeps it. Restoration failure reports `ROLLBACK_FAILED` and leaves
   the remaining image files and recovery links at the paths printed in the diagnostic.

The installer does not open, create or modify a state directory. It does not start, stop or register a daemon. The download/build work directory is removed on exit. Recovery link directories
are kept when restoration fails.

## Where things go

| Path | What it is |
|---|---|
| `~/.local/opt/circular/<version>-<commit>/` | one installation per build identity: `bin/` (`circular`, `circular-daemon`, `Circular.app`), `share/circular/` (`self.json`, `docs/`), `src/` (the release's source tree, with `sdk/typescript/node_modules`) |
| `~/.local/opt/circular/current` | a link to the selected installation |
| `~/.local/bin/circular` | a link to `current/bin/circular`, the command |
| `~/Applications/Circular.app` | a link to `current/bin/Circular.app`, the app |
| `~/.local/opt/circular/install.log` | the output of the build tools from the last run that built an installation |

Why the installer uses these locations

- **Per-user installation.** The user who runs the installer owns the installation. It does not require `sudo`.
- **One directory per build.** The installer leaves existing builds in place. The `current` link selects the active installation. A running daemon or app continues using the build it started with. New builds are installed alongside it.
- **`~/.local/opt/circular`** is the conventional install location. The daemon's own location
  rules name the same place (`crates/cli/src/shell/location.rs`), and take the installation
  `current` selects when they are not running from one. It is outside `~/Library/Application Support/Circular`,
  so nothing that is replaced sits next to the state and the app data you create.
- **`~/.local/bin`** is the usual per-user place for commands, and other command-line tools
  already put theirs there. If it is not on your `PATH`, the installer says so and prints the
  line to add.
- **`~/Applications`** is where macOS looks for one user's apps.
- **The source tree stays.** The CLI and the agent sessions it opens read the public
  documents by their place relative to `sdk/typescript`, and the templates are read from
  `sdk/typescript/templates/`. A packed npm tarball would carry neither the documents nor
  that relation.
- **`Circular.app` stays beside `circular` and `circular-daemon`.** The app runs the
  `circular` beside it to start a daemon, and `circular` runs on the app's Node runtime. The
  link in `~/Applications` points at that place; it is not a second copy.

## Updating and removing

Run the install command for the newer release. It installs into a new `<version>-<commit>` directory and becomes
`current`; the previous one is kept and listed at the end. Running the install command again for the same release selects the existing installation. A daemon that is already running keeps running
the version it started with until you restart it. A daemon registered as a LaunchAgent keeps
the executable it was registered with — the `<version>-<commit>` directory, not `current` —
until you run `circular daemon install --state "$STATE"` again.

### Upgrade an alpha.1 state directory

Before starting the new daemon, export your current SDK program and stop the old daemon.
Review `$STATE/config.toml`. The new daemon refuses the following alpha.1 entries at
startup with `ConfigRejected`. Move each setting you use into its actor declaration,
then remove the old entry from the file and keep the file mode at 0600.

| Remove from `config.toml` | Where the setting goes |
| --- | --- |
| `[http]` | Set the request actor’s `url` and, for other allowed hosts, `capabilities.HttpFetch.hosts`. |
| `allowlist` in `[process]` | Set the executable on each spawn tool’s `program` and grant that `tool_executor` actor `capabilities.ProcessSpawn`. |
| `[[webhook]]` | Declare the `webhook` actor’s `listen` address, `path` and optional `bearer_secret`. |
| `[[notify.channel]]` | Set the `notify` actor’s destination with `program`, `webhook_url` or `webhook_secret`. |

Keep your `[agent]` harness and terminal bindings, settings and search path. Keep the `[process]`
limits you use (`max_concurrent`, `deadline_secs` and `queue_capacity`).
Editing these settings leaves the state directory’s journal in place. The installer leaves
both config and journal untouched. Restart the daemon and apply the updated SDK program.

### Remove a release or uninstall

Before deleting an old release directory, check your LaunchAgent registration and the
absolute paths in your deployed programs. For example, Incident Autopilot can still
call `bin/remediate`, `bin/verify` and `bin/notify` from the previous installation’s
template directory. Redeploy with the new installation or point those declarations at
executables you maintain outside the release directory. Check `tool_executor` programs and
saved harness and terminal bindings for old executable paths too. Restart the daemon
from the selected installation and re-register any LaunchAgent that uses the old binary.

To remove Circular entirely, stop the daemons and tutorial shop before deleting the files.

1. Quit the app. Quitting it does not stop a daemon.
2. For each state directory registered as a LaunchAgent, stop the service and remove its
   registration as in [Running the daemon at login](#running-the-daemon-at-login).
3. For each remaining state directory, including ones the app opened and ones you supplied with `--state`, stop the daemon and check that no process still holds the directory. Launched without
   `--state`, the app opens `$HOME/.circular/state`. Stopping a
   daemon ends its active harness sessions:

   ```sh
   circular daemon stop --state "$STATE"
   circular daemon status --state "$STATE"    # its second line reads: running     no
   ```

4. If you deployed Getting started, its shop runs as a separate background process.
   Find the listener and inspect its command line before stopping it.

   ```sh
   lsof -nP -iTCP:18770 -sTCP:LISTEN
   ```

   For the PID shown, run `ps -p <PID> -o command=`. If it runs the Getting started
   `shop/server.mjs`, use `kill -TERM <PID>` and check the listener again. You can
   keep the edited `~/.local/share/circular-shop/shop.mjs` after uninstalling.

5. Remove each installation's app from LaunchServices, where the installer registered it, then
   delete the files:

   ```sh
   LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
   find ~/.local/opt/circular -path '*/bin/Circular.app' -prune -exec "$LSREGISTER" -u {} \;
   rm -rf ~/.local/opt/circular ~/.local/bin/circular ~/Applications/Circular.app
   ```

6. The daemons' operating logs stay in `~/Library/Logs/Circular`. Delete that directory too if
   you do not want them:

   ```sh
   rm -rf ~/Library/Logs/Circular
   ```

7. macOS stores the app's preferences under its bundle ID in `~/Library/Preferences/app.circular.desktop.plist`. Delete that file too if you do not want
   it:

   ```sh
   rm -f ~/Library/Preferences/app.circular.desktop.plist
   ```

That leaves your state directories and `~/Library/Application Support/Circular` (the app's
own data) alone. It also leaves the download caches the installer's build filled outside
Circular's directories: npm's in `~/.npm`, Electron's in `~/Library/Caches/electron` and
`~/Library/Caches/electron-builder`, and, when it built the daemon from source, cargo's in
`~/.cargo/registry`. Other projects that use npm, Electron or Rust use the same directories.

## Running the daemon at login

`circular daemon install` registers a LaunchAgent plist for one state directory, and
`circular daemon uninstall` removes it. Registration finds `circular-daemon` in the `bin/` of
the installation it runs from, so run it from the installation `current` selects. A
`target/debug` build from a checkout has no LaunchAgent path; start it by hand or from the app.
`$STATE` below is your state directory (QUICKSTART §2).

```sh
"$HOME/.local/opt/circular/current/bin/circular" daemon install --state "$STATE"
```

Registration uses the exact `--state` path. It creates missing state directories with mode 0700. If an existing state directory has unsafe permissions, registration fails and leaves those permissions unchanged. It validates the daemon executable and the state directory before writing the plist. It prints the daemon plist path and does not start the daemon. Copy that
printed path into the variable below (including the full filename):

```sh
DAEMON_PLIST="/path/printed/for/daemon.plist"
DOMAIN="gui/$(id -u)"
launchctl bootstrap "$DOMAIN" "$DAEMON_PLIST"
DAEMON_LABEL=$(/usr/libexec/PlistBuddy -c 'Print :Label' "$DAEMON_PLIST")
launchctl print "$DOMAIN/$DAEMON_LABEL"
test -S "$STATE/daemon.sock"
# The daemon stands when launchctl reports state = running and the socket exists.
```

Use the same state directory path to stop the service and remove its registration:

```sh
launchctl bootout "$DOMAIN/$DAEMON_LABEL"
"$HOME/.local/opt/circular/current/bin/circular" daemon uninstall --state "$STATE"
```

Uninstall removes the plist and keeps the state directory. It also works after removing an old
installation, when run from another installation. Registering, bootstrapping and tearing
down the LaunchAgent requires a logged-in macOS session; none of it works from a background
or sandboxed shell.

## Reasons and exit codes

The installer reports problems as `install: <REASON>: <what happened and what to do>`. Programs can match the fixed `<REASON>` code. A failure prints such a line and exits with the code below. Three reasons select a
source-build fallback. The installer then checks for Rust and Python before starting that build.

| Exit code | Reasons | Meaning |
|---|---|---|
| 0 | | installed, or `--help` |
| 2 | `USAGE` | an unknown argument, or an option without its path |
| 3 | `UNSUPPORTED_PLATFORM`, `NODE_REQUIRED`, `DEVELOPER_TOOLS_REQUIRED`, `RUST_REQUIRED` | this Mac lacks something the installer needs |
| 4 | `SOURCE_UNAVAILABLE`, `ASSET_UNAVAILABLE`, `ASSET_CHECKSUM_MISSING`, `ASSET_CHECKSUM_MISMATCH`, `ASSET_INVALID`, `ASSET_NOT_RUNNABLE`, `ASSET_SOURCE_MISMATCH` | the tag's source or a daemon asset could not be fetched or verified |
| 5 | `LOCATION_OCCUPIED`, `WORK_DIRECTORY_UNAVAILABLE` | a location cannot be used, placement or link selection failed and was rolled back, or no work directory can be made in `$TMPDIR` |
| 6 | `BUILD_FAILED` | building the daemon, the CLI or the app failed; the end of the build's output is above the line, and all of it is in `install.log` |
| 7 | `IMAGE_CHECK_FAILED` | the new installation is incomplete or does not run; nothing was installed |
| 8 | `ROLLBACK_FAILED`, `CLEANUP_FAILED` | restoration failed or temporary link files could not be removed; the diagnostic names the remaining paths to inspect before rerunning |
| 130 | | interrupted by a signal (Ctrl-C, hang-up or terminate); no reason line is printed, and the work directory and a staging directory not yet placed are removed |
| — (goes on) | `ASSET_UNAVAILABLE` | the release's daemon asset could not be downloaded (the line quotes `curl`, for example an HTTP 404) |
| — (goes on) | `ASSET_CHECKSUM_MISSING` | the release's asset has no `.sha256` that could be downloaded |
| — (goes on) | `ASSET_NOT_RUNNABLE` | the release's daemon does not run on this Mac; what it printed follows, each line starting `circular-daemon --version:` |
| — (goes on) | `APP_NOT_REGISTERED` | macOS's app registry (LaunchServices) refused the new `Circular.app` (the line quotes `lsregister`); everything is installed, and the Dock may show an earlier build's icon until you log out |

The three `ASSET_*` "goes on" reasons stop the installer instead when the asset came from `--daemon`,
because then there is no release to fall back from.

## Installing from a checkout (contributors)

```sh
scripts/install.sh --source .                          # builds the daemon with Rust too
python3 scripts/build-artifact.py                      # or build the daemon asset first,
scripts/install.sh --source . --daemon dist/circular-daemon-aarch64-apple-darwin.tar.gz
```

`--source` installs the committed `HEAD` of that checkout; uncommitted changes are not
included, and the installer says so. The version is then that commit, not a tag. `--daemon`
takes an asset with its `.sha256` beside it, and the same strict check applies: it must be built
from that same commit. The remaining steps follow the one-line installation procedure.

## Publishing a release

`scripts/build-artifact.py` builds the daemon asset, and nothing else:

```sh
python3 scripts/build-artifact.py
# dist/circular-daemon-aarch64-apple-darwin.tar.gz
# dist/circular-daemon-aarch64-apple-darwin.tar.gz.sha256
```

A release is made in this order:

1. Set `CIRCULAR_TAG` at the top of `scripts/install.sh` to the new tag, and commit that in the
   published repository.
2. Tag that commit with the same name.
3. In a clean checkout of that commit, run `python3 scripts/build-artifact.py`.
4. Attach both files to the GitHub release of that tag.

The installer compares the asset's commit with the source it clones for its tag and refuses a
mismatch, so the asset must come from the published repository's commit, not from another
repository's. The one-line command names the same tag in its URL. The script needs Rust, the
Xcode command-line tools and Python 3.9 or newer; the macOS `python3` is enough.

The script refuses, before it builds anything, a checkout with uncommitted or untracked files,
because the installer refuses an asset built from one. The build stops if the output file already exists in `dist/`. A refusal or failure is one line, `build-artifact: <REASON>: <what happened>`, with
the installer's word and exit code for the same fact: `ASSET_SOURCE_MISMATCH` (4) for such a
checkout, `LOCATION_OCCUPIED` (5) for an asset already in `dist/`, `BUILD_FAILED` (6) for
anything else.

The asset holds one directory, `circular-daemon-aarch64-apple-darwin/`, with
`bin/circular-daemon`, `self.json` (the build's identity and compatibility axes) and `docs/`
(the offline document bundle). The installer copies the first to `bin/` and the other two to
`share/circular/`.

## Tests

```sh
python3 -m unittest scripts/test_install.py scripts/test_build_artifact.py
```

The installer's tests run the real `install.sh` with a new `HOME` in a temporary directory. A
copy of the script whose two constants point at a local stand-in repository shows that it
fetches only its own tag's asset and source. The end-to-end case installs for real from this
checkout. It then registers the installed daemon as a LaunchAgent, and starts and stops the
installed daemon, each with its own `HOME`: a short directory under `/tmp`, because a socket
path must fit in 103 bytes. Registration does not call `launchctl`. It also asks the installed
`circular daemon status` which daemon it would start. The CLI reads the account's home
directory rather than `HOME`, so that one question uses a private state directory below your
real home, which it removes; it writes nothing else there. The end-to-end case runs only when
`dist/` holds the daemon asset of this checkout's `HEAD`.
