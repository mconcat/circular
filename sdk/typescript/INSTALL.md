# The `circular` CLI component

You may be reading this from inside an installation, at
`<prefix>/src/sdk/typescript/INSTALL.md`. The one-line installer (`scripts/install.sh`) installs the daemon, the desktop app and this CLI together. It keeps the CLI in its source tree. Follow `<prefix>/src/QUICKSTART.md` to run a pipeline and observe it.

This package provides the `circular` command line. Run `circular --help` for its commands.
The daemon binary (`circular-daemon`) is a separate build product installed by the same installer, not
by this package. Installing the CLI does not contact a daemon. The installer runs `npm ci` in this directory using Node.js 22.12 or newer from `PATH`. After installation, `circular` runs this directory's `circular.mjs` using the Node runtime in `<prefix>/bin/Circular.app` (`scripts/circular-launcher.sh`).

## Requirements

| What | Value | Why |
|---|---|---|
| Node.js | `>= 22` (`engines.node`) | CLI modules use `import.meta.dirname`. The app installer requires Node.js 22.12 or later. |

## Verifying an install

```sh
circular --version | grep -E '^circular [0-9]'    # exit 0
circular edit --help
```

## What this package does not do

- Installing this package does not start the daemon. `circular edit --state <dir> --pipeline <hex>`
  opens a session for one pipeline of a running daemon. `circular pipeline list --state <dir>`
  lists its pipelines. `circular pipeline create --state <dir>` creates one and prints its ProjectId.
- It does not publish to the npm registry (`private: true`).
- The CLI does not read product settings from environment variables.
