#!/bin/sh
# Circular installer: builds Circular on this Mac and installs it for this user.
#
#     curl -fsSL https://raw.githubusercontent.com/mconcat/circular/<tag>/scripts/install.sh | sh
#
# It installs one release: the tag named below, and nothing else. Only the daemon comes
# prebuilt, from that release's asset. The rest is the same tag's source tree, kept in the
# installation: the CLI runs from its sdk/typescript (where it finds the public documents
# beside it), after npm ci there with the Node.js already on this machine, and Circular.app
# is built from its ui/app. The asset must be built from exactly the tag's commit.
# Nothing is signed by us and nothing needs to be: the downloaded daemon keeps the ad-hoc
# signature its linker gave it, and what is built on this machine carries no quarantine.
# When the release's daemon cannot be downloaded, has no checksum or does not run here, the
# installer says which with a reason code and builds the daemon from the same source with Rust.
# The screen gets one line per step. What the build tools print goes to install.log in the
# installation root; a failed build shows the end of that log and names the step.
#
# Where it goes (scripts/INSTALL.md has the reasons):
#   ~/.local/opt/circular/<version>-<commit>/   one installation per build identity:
#                                               bin/, share/circular/, src/ (the source tree)
#   ~/.local/opt/circular/current               the selected one
#   ~/.local/bin/circular                       the command
#   ~/Applications/Circular.app                 the app
# It never opens, creates or changes a state directory, and never starts, stops or
# registers a daemon: one already running keeps running the version it started with.
#
# Contributors install from a checkout instead of a release:
#   scripts/install.sh --source <checkout> [--daemon <asset>.tar.gz]
set -eu

# The one place this installer names where Circular is published, and the one release it
# installs. A release sets the tag here in the commit the tag then points to.
CIRCULAR_REPO='https://github.com/mconcat/circular'
CIRCULAR_TAG='v0.1.0-alpha.2'

TARGET='aarch64-apple-darwin'
ASSET="circular-daemon-$TARGET"
# A Finder or Dock launch has this PATH; the installed command must work with it.
GUI_PATH='/usr/bin:/bin:/usr/sbin:/sbin'

usage() {
    cat <<'USAGE'
Usage: curl -fsSL <URL of install.sh at a release tag> | sh
       scripts/install.sh [--source <checkout>] [--daemon <asset>.tar.gz]

Builds and installs Circular for this user on an Apple Silicon Mac. Without --source, the installer uses the release specified in this script.

  --source <checkout>   build from the committed HEAD of this git checkout instead of
                        the release
  --daemon <file>       install this daemon asset (with <file>.sha256 beside it) instead
                        of downloading one; it must be built from the same commit

Requires Node.js 22.12.0 or newer and the Xcode command-line tools. Building the daemon from
source requires Rust (https://rustup.rs).

It prints one line per step. The output of npm, Electron's download, electron-builder and
cargo goes to ~/.local/opt/circular/install.log instead.
USAGE
}

# The installation log. Lines written before it is opened wait in $early; it is opened only
# when a new installation is built, so a refusal before that leaves HOME as it was.
LOG=
early=
log() {
    if [ -n "$LOG" ]; then
        printf '%s\n' "$*" >>"$LOG"
    else
        early="$early$*
"
    fi
}
# A step remembers where its own lines start in the log, so a failure shows only those.
step() {
    step_name=$*
    printf '==> %s\n' "$*"
    log "==> $*"
    [ -z "$LOG" ] || step_from=$(($(wc -l <"$LOG") + 1))
}
note() { log "    $*"; }
say() {
    printf '%s\n' "$*"
    log "$*"
}
# fail <exit code> <reason> <sentence>: the reason is a stable word an agent can match.
fail() {
    printf 'install: %s: %s\n' "$2" "$3" >&2
    log "install: $2: $3"
    exit "$1"
}
# A build tool failed: show the end of what its step wrote to the log, then name the step and the log.
build_failed() {
    tail -n +"$step_from" "$LOG" | tail -n 20 | sed 's/^/    /' >&2
    fail 6 BUILD_FAILED "$1 during \"$step_name\". The last lines of output are above. See $LOG for the full output."
}

# A path the installer may replace is absent or a link into the installation root.
replaceable() {
    [ ! -e "$1" ] && [ ! -L "$1" ] && return 0
    [ -L "$1" ] || return 1
    case $(readlink -- "$1") in "$ROOT"/*) return 0 ;; esac
    return 1
}

# Own image placement and all three links until selection has either finished or rolled back.
select_installation() {
    node -e '
const fs = require("node:fs");
const path = require("node:path");
const [root, id, stage, command, app] = process.argv.slice(1);
const image = path.join(root, id);
const links = [
  { link: command, target: path.join(root, "current/bin/circular") },
  { link: app, target: path.join(root, "current/bin/Circular.app") },
  { link: path.join(root, "current"), target: id },
];
const changed = [];
let placed = false;
let keepRecovery = false;
const describe = error => `${error.code ?? "UNKNOWN"}: ${error.message}`;
const report = (reason, message) => console.error(`install: ${reason}: ${message}`);
// Finish this synchronous filesystem operation before handling a catchable signal.
for (const signal of ["SIGHUP", "SIGINT", "SIGTERM"]) {
  process.on(signal, () => process.exit(130));
}
try {
  // Prepare both the replacement and the old target beside each destination. Each
  // rename (including restoration) therefore stays on that destination filesystem.
  for (const item of links) {
    fs.mkdirSync(path.dirname(item.link), { recursive: true });
    item.directory = fs.mkdtempSync(path.join(path.dirname(item.link), ".circular-install-"));
    item.next = path.join(item.directory, "next-link");
    let previous;
    try {
      previous = fs.readlinkSync(item.link);
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
    if (previous !== undefined) {
      item.previous = path.join(item.directory, "previous-link");
      fs.symlinkSync(previous, item.previous);
    }
    fs.symlinkSync(item.target, item.next);
  }
  if (stage) {
    fs.renameSync(stage, image);
    placed = true;
  }
  for (const item of links) {
    fs.renameSync(item.next, item.link);
    changed.push(item);
  }
} catch (error) {
  const failures = [];
  for (const item of changed.reverse()) {
    try {
      if (item.previous) fs.renameSync(item.previous, item.link);
      else fs.unlinkSync(item.link);
    } catch (restoreError) {
      failures.push(`${item.link}: ${describe(restoreError)}`);
    }
  }
  // Keep the image if a link could not be restored: it may still refer to this image.
  if (placed && failures.length === 0) {
    try { fs.rmSync(image, { recursive: true }); }
    catch (removeError) { failures.push(`${image}: ${describe(removeError)}`); }
  }
  if (failures.length) {
    keepRecovery = true;
    report("ROLLBACK_FAILED", `${describe(error)}. Part of the installation remains: ${failures.join("; ")}. Recovery files are in ${links.filter(item => item.directory).map(item => item.directory).join(", ")}. Inspect these paths before running the installer again.`);
    process.exitCode = 8;
  } else {
    report("LOCATION_OCCUPIED", `${describe(error)}. The previous installation was restored. Fix the reported problem and rerun the installer.`);
    process.exitCode = 5;
  }
} finally {
  if (!keepRecovery) {
    const outcome = process.exitCode === 5 ? "previous installation restored" : `${id} selected`;
    for (const item of links) {
      if (!item.directory) continue;
      try { fs.rmSync(item.directory, { recursive: true }); }
      catch (error) {
        report("CLEANUP_FAILED", `${item.directory}: ${describe(error)}. Installation status: ${outcome}. Check the installation before removing these temporary link files.`);
        process.exitCode = 8;
      }
    }
  }
}
' "$ROOT" "$id" "$stage" "$command_link" "$app_link"
}

# The prebuilt daemon cannot be used: say why with its reason code, and build from source.
degrade() {
    fallback=$2
    printf 'install: %s: %s; the daemon will be built from source\n' "$1" "$2" >&2
    log "install: $1: $2; the daemon will be built from source"
}

# Verify <archive> against <archive>.sha256 (both present) and unpack it into $work/daemon.
unpack_asset() {
    expected=$(awk 'NR == 1 { print $1 }' "$1.sha256")
    actual=$(/usr/bin/shasum -a 256 "$1" | awk '{ print $1 }')
    [ -n "$expected" ] && [ "$expected" = "$actual" ] \
        || fail 4 ASSET_CHECKSUM_MISMATCH "daemon asset SHA-256 mismatch: computed $actual, expected ${expected:-nothing}"
    rm -rf "$work/daemon"
    mkdir "$work/daemon" || fail 5 WORK_DIRECTORY_UNAVAILABLE "cannot create $work/daemon"
    /usr/bin/tar -xzf "$1" -C "$work/daemon" || fail 4 ASSET_INVALID "cannot unpack $1"
    asset_dir="$work/daemon/$ASSET"
    [ -x "$asset_dir/bin/circular-daemon" ] && [ -f "$asset_dir/self.json" ] \
        && [ -f "$asset_dir/docs/index.json" ] \
        || fail 4 ASSET_INVALID "in $1, $ASSET/ must contain an executable bin/circular-daemon, self.json and docs/index.json"
    note "SHA-256 $actual"
}

# Run the unpacked daemon once. Its output is kept in $daemon_says either way.
asset_runs() {
    daemon_says=$("$asset_dir/bin/circular-daemon" --version 2>&1 </dev/null)
}

# Show what a daemon that did not run said, instead of discarding it.
show_daemon_says() {
    printf '%s\n' "$daemon_says" | head -n 20 | sed 's/^/    circular-daemon --version: /' >&2
}

# The daemon asset in $asset_dir must be built from $commit, from a clean tree. Sets
# $built (the commit, 12 digits) and $version from its self.json.
check_identity() {
    built=$(node -e '
const { identity } = JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8"));
if (!/^[0-9a-f]{12}$/.test(identity.git_sha) || typeof identity.git_dirty !== "boolean"
    || !/^[0-9A-Za-z.+-]+$/.test(identity.version)) process.exit(1);
console.log(`${identity.git_sha}${identity.git_dirty ? "-dirty" : ""} ${identity.version}`);
' "$asset_dir/self.json") || fail 4 ASSET_INVALID 'the daemon asset has no build identity in self.json'
    version=${built#* }
    built=${built%% *}
    case $built in
        *-dirty) fail 4 ASSET_SOURCE_MISMATCH 'the daemon asset was built from a tree with uncommitted changes' ;;
    esac
    case $commit in
        "$built"*) ;;
        *) fail 4 ASSET_SOURCE_MISMATCH "daemon asset commit $built does not match source commit $short" ;;
    esac
}

# What an image check found wrong: on the screen, before the failure line it leads to.
missing() {
    printf '    %s\n' "$*" >&2
    log "    $*"
}

# Check an installed image and run its two commands the way Finder and the Dock would.
check_image() {
    for program in bin/circular-daemon bin/circular bin/Circular.app/Contents/MacOS/Circular; do
        [ -f "$1/$program" ] && [ -x "$1/$program" ] || { missing "missing $program"; return 1; }
    done
    for file in share/circular/self.json share/circular/docs/index.json src/QUICKSTART.md \
        src/sdk/typescript/circular.mjs src/sdk/typescript/build-info.json; do
        [ -f "$1/$file" ] || { missing "missing $file"; return 1; }
    done
    daemon_version=$("$1/bin/circular-daemon" --version </dev/null 2>&1) \
        || { missing "circular-daemon --version failed: $daemon_version"; return 1; }
    cli_version=$(PATH=$GUI_PATH "$1/bin/circular" --version </dev/null 2>&1) \
        || { missing "circular --version failed: $cli_version"; return 1; }
    node -e '
const fs = require("node:fs");
const path = require("node:path");
const sdk = path.join(process.argv[1], "src/sdk/typescript");
const manifest = JSON.parse(fs.readFileSync(path.join(sdk, "package.json"), "utf8"));
for (const dependency of Object.keys(manifest.dependencies ?? {})) {
  if (!fs.existsSync(path.join(sdk, "node_modules", dependency, "package.json"))) {
    console.error(`    missing dependency ${dependency} in src/sdk/typescript/node_modules`);
    process.exit(1);
  }
}
const { identity } = JSON.parse(fs.readFileSync(path.join(process.argv[1], "share/circular/self.json"), "utf8"));
const [commit, cliCommit, daemon, cli] = process.argv.slice(2);
const expectedDaemon = `circular-daemon ${identity.version} (${identity.git_sha} ${identity.commit_date} ${identity.target})`;
const expectedCli = `circular ${manifest.version} (${cliCommit})`;
if (identity.git_sha !== commit.slice(0, 12) || identity.git_dirty !== false
    || manifest.version !== identity.version || daemon.split("\n")[0] !== expectedDaemon || cli !== expectedCli) {
  console.error(`    version mismatch for source ${commit}: expected ${expectedDaemon} and ${expectedCli}, got ${daemon} and ${cli}`);
  process.exit(1);
}
' "$1" "$commit" "$cli_commit" "$daemon_version" "$cli_version" || return 1
    note "$(printf '%s\n' "$daemon_version" | head -n 1)"
    note "$(printf '%s\n' "$cli_version" | head -n 1)"
}

main() {
    source_dir=
    daemon_file=
    while [ "$#" -gt 0 ]; do
        case $1 in
            -h|--help) usage; exit 0 ;;
            --source|--daemon)
                [ "$#" -ge 2 ] && [ -n "$2" ] || fail 2 USAGE "$1 needs a path"
                case $1 in --source) source_dir=$2 ;; *) daemon_file=$2 ;; esac
                shift 2 ;;
            *) usage >&2; fail 2 USAGE "unknown argument: $1" ;;
        esac
    done
    if [ -n "$source_dir" ]; then
        [ -d "$source_dir" ] || fail 4 SOURCE_UNAVAILABLE "no such directory: $source_dir"
        source_dir=$(CDPATH= cd -- "$source_dir" && pwd -P) \
            || fail 4 SOURCE_UNAVAILABLE "cannot enter $source_dir"
    fi
    if [ -n "$daemon_file" ]; then
        case $daemon_file in /*) ;; *) daemon_file=$(pwd -P)/$daemon_file ;; esac
    fi

    ROOT=$HOME/.local/opt/circular
    command_link=$HOME/.local/bin/circular
    app_link=$HOME/Applications/Circular.app

    if [ -z "$source_dir" ]; then
        say "Circular installer: installing Circular $CIRCULAR_TAG."
        say 'The installer builds the CLI and Circular.app locally with Node.js.'
        say "It uses the release's prebuilt daemon when available and builds the daemon with Rust if needed."
    elif [ -z "$daemon_file" ]; then
        say "Circular installer: installing from $source_dir; the daemon is built with Rust, the CLI and Circular.app with your Node.js."
    else
        say "Circular installer: installing from $source_dir with the daemon asset $daemon_file."
    fi

    step 'Checking this Mac'
    [ "$(/usr/bin/uname -s)" = Darwin ] \
        || fail 3 UNSUPPORTED_PLATFORM "Circular runs on macOS; this system is $(/usr/bin/uname -s)"
    [ "$(/usr/sbin/sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] \
        || fail 3 UNSUPPORTED_PLATFORM 'Circular runs on Apple Silicon Macs; this Mac has an Intel processor'
    note "macOS $(/usr/bin/sw_vers -productVersion), Apple Silicon"

    step 'Checking Node.js'
    command -v node >/dev/null 2>&1 \
        || fail 3 NODE_REQUIRED 'Node.js 22.12 or newer is required; install it (https://nodejs.org or your version manager) and rerun'
    # The pinned Electron declares engines.node >= 22.12.0; the app build needs it.
    node -e 'const [a, b] = process.versions.node.split(".").map(Number); process.exit(a > 22 || (a === 22 && b >= 12) ? 0 : 1)' 2>/dev/null \
        || fail 3 NODE_REQUIRED "Node.js 22.12 or newer is required; this one is $(node --version 2>/dev/null || echo 'not runnable')"
    command -v npm >/dev/null 2>&1 || fail 3 NODE_REQUIRED 'npm is required; it comes with Node.js'
    note "node $(node --version), npm $(npm --version)"

    step 'Checking the Xcode command-line tools'
    # Checked first: without them /usr/bin/git opens an installation dialog instead of running.
    /usr/bin/xcode-select -p >/dev/null 2>&1 \
        || fail 3 DEVELOPER_TOOLS_REQUIRED 'the Xcode command-line tools provide git and the compiler for a source build. Run xcode-select --install, then rerun the installer'
    git --version >/dev/null 2>&1 || fail 3 DEVELOPER_TOOLS_REQUIRED 'could not run git, which the installer requires'
    note "$(git --version)"

    step "Checking the install locations under $HOME"
    if [ -e "$ROOT" ] || [ -L "$ROOT" ]; then
        [ -d "$ROOT" ] && [ ! -L "$ROOT" ] || fail 5 LOCATION_OCCUPIED "$ROOT must be a directory and cannot be a symlink. Move it aside and rerun"
    fi
    if [ -e "$ROOT/current" ] || [ -L "$ROOT/current" ]; then
        [ -L "$ROOT/current" ] || fail 5 LOCATION_OCCUPIED "$ROOT/current is not the installer's link. Move it aside and rerun the installer"
    fi
    for link in "$command_link" "$app_link"; do
        replaceable "$link" || fail 5 LOCATION_OCCUPIED "$link exists and does not link into $ROOT. Move it aside and rerun the installer"
    done

    work=$(mktemp -d "${TMPDIR:-/tmp}/circular-install.XXXXXX") \
        || fail 5 WORK_DIRECTORY_UNAVAILABLE "cannot create a work directory in ${TMPDIR:-/tmp}"
    stage=
    trap 'rm -rf "$work" ${stage:+"$stage"}' EXIT
    trap 'exit 130' HUP INT TERM

    asset_dir=
    fallback=
    if [ -n "$daemon_file" ]; then
        step "Checking the daemon asset $daemon_file"
        [ -f "$daemon_file" ] || fail 4 ASSET_UNAVAILABLE "no daemon asset at $daemon_file"
        [ -f "$daemon_file.sha256" ] \
            || fail 4 ASSET_CHECKSUM_MISSING "no checksum beside the daemon asset: $daemon_file.sha256"
        unpack_asset "$daemon_file"
        if ! asset_runs; then
            show_daemon_says
            fail 4 ASSET_NOT_RUNNABLE "$daemon_file contains a circular-daemon executable that cannot run on this Mac. See its output above."
        fi
    elif [ -z "$source_dir" ]; then
        step "Downloading the prebuilt daemon for $CIRCULAR_TAG: $ASSET.tar.gz"
        base="$CIRCULAR_REPO/releases/download/$CIRCULAR_TAG/$ASSET.tar.gz"
        if ! said=$(/usr/bin/curl -fsSL -o "$work/$ASSET.tar.gz" "$base" 2>&1 </dev/null); then
            degrade ASSET_UNAVAILABLE "cannot download $base: $said"
        elif ! said=$(/usr/bin/curl -fsSL -o "$work/$ASSET.tar.gz.sha256" "$base.sha256" 2>&1 </dev/null); then
            degrade ASSET_CHECKSUM_MISSING "cannot download $base.sha256: $said"
        else
            unpack_asset "$work/$ASSET.tar.gz"
            if ! asset_runs; then
                asset_dir=
                degrade ASSET_NOT_RUNNABLE 'the prebuilt circular-daemon does not run on this Mac; its output follows'
                show_daemon_says
            fi
        fi
    else
        fallback='installing from a checkout without --daemon'
    fi

    if [ -n "$source_dir" ]; then
        git -C "$source_dir" rev-parse --verify -q HEAD >/dev/null 2>&1 \
            || fail 4 SOURCE_UNAVAILABLE "$source_dir is not a git checkout with a commit"
        if [ -z "$(git -C "$source_dir" status --porcelain --untracked-files=no 2>/dev/null)" ]; then
            step "Reading the source from the HEAD commit in $source_dir"
        else
            step "Reading the source from the HEAD commit in $source_dir. Uncommitted changes are excluded."
        fi
        git -c advice.detachedHead=false clone --quiet --depth 1 "file://$source_dir" "$work/source" </dev/null \
            || fail 4 SOURCE_UNAVAILABLE "cannot clone $source_dir"
    else
        step "Downloading the source for $CIRCULAR_TAG"
        git -c advice.detachedHead=false clone --quiet --depth 1 --branch "$CIRCULAR_TAG" "$CIRCULAR_REPO" "$work/source" </dev/null \
            || fail 4 SOURCE_UNAVAILABLE "cannot clone the tag $CIRCULAR_TAG from $CIRCULAR_REPO"
    fi
    commit=$(git -C "$work/source" rev-parse HEAD) \
        || fail 4 SOURCE_UNAVAILABLE 'the fetched source has no commit'
    cli_commit=$(git -C "$work/source" rev-parse --short=8 HEAD) \
        || fail 4 SOURCE_UNAVAILABLE 'could not read the source commit for the CLI'
    short=$(printf '%.12s' "$commit")
    note "commit $short"

    [ -z "$asset_dir" ] || check_identity

    id=
    for installed in "$ROOT"/*-"$short"; do
        [ -d "$installed" ] && [ ! -L "$installed" ] || continue
        step "Circular $(basename -- "$installed") is already installed; checking it"
        check_image "$installed" \
            || fail 5 LOCATION_OCCUPIED "$installed is incomplete; remove it and rerun"
        id=$(basename -- "$installed")
    done

    if [ -z "$id" ]; then
        if [ -z "$asset_dir" ]; then
            command -v cargo >/dev/null 2>&1 \
                || fail 3 RUST_REQUIRED "$fallback. Building the daemon requires Rust. Install Rust from https://rustup.rs and rerun the installer"
            command -v python3 >/dev/null 2>&1 \
                || fail 3 DEVELOPER_TOOLS_REQUIRED 'python3 (from the Xcode command-line tools) is required to build the daemon'
        fi
        mkdir -p "$ROOT" || fail 5 LOCATION_OCCUPIED "cannot create $ROOT"
        # One log per installation that builds; the previous one is replaced.
        printf '%s' "$early" >"$ROOT/install.log" || fail 5 LOCATION_OCCUPIED "cannot write $ROOT/install.log"
        LOG=$ROOT/install.log
        stage=$(mktemp -d "$ROOT/.stage-XXXXXX") || fail 5 LOCATION_OCCUPIED "cannot create a staging directory in $ROOT"
        # The source tree becomes part of the installation; everything below builds in it.
        src=$stage/src
        mv "$work/source" "$src" && mkdir "$stage/bin" \
            || fail 6 BUILD_FAILED "cannot move the source into $stage"

        if [ -z "$asset_dir" ]; then
            step 'Building the daemon from source with Rust (a few minutes)'
            # build-artifact.py keeps cargo's messages in target/artifact-build.log, which goes away
            # with the staging directory, and prints the errors of a failed build itself. A failure
            # keeps both in the log, its own lines last.
            if ! (cd "$src" && python3 scripts/build-artifact.py) >"$work/build-artifact.out" 2>&1 </dev/null; then
                cat "$src/target/artifact-build.log" >>"$LOG" 2>/dev/null || true
                cat "$work/build-artifact.out" >>"$LOG"
                build_failed 'the daemon build failed'
            fi
            cat "$work/build-artifact.out" >>"$LOG"
            mv "$src/dist/$ASSET.tar.gz" "$src/dist/$ASSET.tar.gz.sha256" "$work/" \
                && rm -rf "$src/target" "$src/dist" "$src/BUILD_INFO" \
                || fail 6 BUILD_FAILED 'cannot remove the daemon build files from the source tree'
            unpack_asset "$work/$ASSET.tar.gz"
            check_identity
        fi
        id=$version-$built

        step 'Installing the SDK and CLI dependencies'
        (cd "$src/sdk/typescript" && npm ci --no-audit --no-fund --no-update-notifier) >>"$LOG" 2>&1 </dev/null \
            || build_failed 'npm ci failed in sdk/typescript'
        # What `circular --version` prints; the source tree keeps no .git to ask.
        (cd "$src/sdk/typescript" && node scripts/write-build-info.mjs) >>"$LOG" 2>&1 </dev/null \
            || build_failed 'cannot write sdk/typescript/build-info.json'

        step 'Installing the desktop app dependencies'
        (cd "$src/ui/app" && npm ci --no-audit --no-fund --no-update-notifier) >>"$LOG" 2>&1 </dev/null \
            || build_failed 'npm ci failed in ui/app'
        # Electron no longer downloads itself during npm ci; its package names this command.
        step 'Downloading Electron'
        (cd "$src/ui/app" && ./node_modules/.bin/install-electron) >>"$LOG" 2>&1 </dev/null \
            || build_failed 'the Electron download failed'
        step 'Building Circular.app'
        (cd "$src/ui/app" && npm run --no-update-notifier dist -- --dir --out "$work/app") >>"$LOG" 2>&1 </dev/null \
            || build_failed 'the app build failed'
        set -- "$work/app"/*/Circular.app
        [ "$#" -eq 1 ] && [ -d "$1" ] || fail 6 BUILD_FAILED 'expected the app build to produce exactly one Circular.app directory'
        # The app carries what it runs; its build tools and the clone's history are not kept.
        mv "$1" "$stage/bin/Circular.app" \
            && rm -rf "$src/ui/app/node_modules" "$src/ui/app/.npm-cache" "$src/ui/app/.electron-cache" "$src/.git" \
            && cp "$src/scripts/circular-launcher.sh" "$stage/bin/circular" \
            && chmod 755 "$stage/bin/circular" \
            && cp "$asset_dir/bin/circular-daemon" "$stage/bin/circular-daemon" \
            && mkdir -p "$stage/share/circular" \
            && cp "$asset_dir/self.json" "$stage/share/circular/self.json" \
            && cp -R "$asset_dir/docs" "$stage/share/circular/docs" \
            || fail 6 BUILD_FAILED 'cannot assemble the new installation'

        step 'Checking the new installation'
        check_image "$stage" || fail 7 IMAGE_CHECK_FAILED 'the new installation is incomplete or does not run; nothing was installed'
        [ ! -e "$ROOT/$id" ] || fail 5 LOCATION_OCCUPIED "$ROOT/$id appeared while building; rerun"
        chmod 755 "$stage" || fail 5 LOCATION_OCCUPIED "cannot set permissions on $stage"
    fi

    step "Selecting $id"
    select_installation || exit "$?"
    stage=
    # LaunchServices keeps one icon per bundle id; a machine that ran an earlier build shows that
    # build's icon until the new bundle is registered. What lsregister says goes into the one line.
    if ! said=$(/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
        -f "$ROOT/$id/bin/Circular.app" 2>&1 </dev/null); then
        said=$(printf '%s' "$said" | tr '\n' ' ' | sed 's/ *$//')
        printf 'install: APP_NOT_REGISTERED: macOS did not register %s (lsregister: %s); the Dock may show an earlier icon until you log out\n' "$ROOT/$id/bin/Circular.app" "$said" >&2
        log "install: APP_NOT_REGISTERED: lsregister: $said"
    elif [ -n "$said" ]; then
        log "$said"
    fi

    printf '\nInstalled Circular %s in %s\n' "$id" "$ROOT/$id"
    printf '  command  %s\n' "$command_link"
    printf '  app      %s\n' "$app_link"
    printf '  guide    %s\n' "$ROOT/current/src/QUICKSTART.md"
    [ -z "$LOG" ] || printf '  log      %s\n' "$LOG"
    others=
    for installed in "$ROOT"/*; do
        [ -d "$installed" ] && [ ! -L "$installed" ] && [ "$installed" != "$ROOT/$id" ] || continue
        others="$others $(basename -- "$installed")"
    done
    if [ -n "$others" ]; then
        printf 'Other installed versions:%s\n' "$others"
        printf '  Before removing an old version, update deployed executable paths and LaunchAgent registrations.\n'
        printf '  See %s/current/src/scripts/INSTALL.md for upgrade and removal steps.\n' "$ROOT"
    fi
    printf 'A running daemon continues to use the version it started with.\n'
    case ":$PATH:" in
        *":$HOME/.local/bin:"*) ;;
        *) printf '\n%s is not on your PATH. Add it (zsh):\n' "$HOME/.local/bin"
           printf "  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.zprofile && . ~/.zprofile\n" ;;
    esac
    printf '\nOpen %s or run circular --help.\n' "$app_link"
}

main "$@"
