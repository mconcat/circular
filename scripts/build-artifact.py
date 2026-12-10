#!/usr/bin/env python3
"""Build the daemon release archive for macOS on Apple Silicon.

Run from a clean checkout of the published repository at the release tag:

    python3 scripts/build-artifact.py

It writes two files to dist/:

    circular-daemon-<target>.tar.gz          the asset
    circular-daemon-<target>.tar.gz.sha256   its SHA-256, in `shasum -a 256` format

The archive contains one directory, circular-daemon-<target>/. It includes bin/circular-daemon, the offline documentation in docs/, and self.json. scripts/artifact-self.rs derives the build identity and compatibility information for self.json from the libraries linked into the daemon.
The archive also includes NOTICE, LICENSE and vendor/cel/LICENSE.

scripts/install.sh builds the CLI and Circular.app locally from the same source. If the release has no daemon asset for the machine, the installer also runs this script. Requires Rust, the Xcode command-line tools and
Python 3.9 or newer (the macOS system python3). No signing or notarization happens here.

The identity comes from git when the checkout has .git, otherwise from BUILD_INFO at the
workspace root. The build stops if the source contains uncommitted changes or untracked files. The installer rejects daemon archives built from such sources.
The build stops if the archive or its checksum file already exists. The final error line reads
`build-artifact: <REASON>: <sentence>`. The exit codes match install.sh
(ASSET_SOURCE_MISMATCH 4, LOCATION_OCCUPIED 5, BUILD_FAILED 6).
If Cargo fails, its errors and up to 20 trailing non-JSON log lines appear first.
docs/index.json lists the unchanged Markdown pages copied from reference into the offline bundle.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
# The one executable this asset carries. The `circular` launcher and Circular.app are
# installed beside it by scripts/install.sh.
BINARIES = ("circular-daemon",)

class Refused(Exception):
    """A failure with the reason word and exit code install.sh's table gives the same fact."""

    def __init__(self, code, reason, sentence):
        super().__init__(sentence)
        self.code = code
        self.reason = reason

def asset_name(target):
    """The file name a release publishes for one target; install.sh spells the same name."""
    return f"circular-daemon-{target}"

def run(args, *, cwd=ROOT, **kwargs):
    return subprocess.run([str(arg) for arg in args], cwd=cwd, check=True,
                          text=True, **kwargs)

def output(args, **kwargs):
    return run(args, stdout=subprocess.PIPE, **kwargs).stdout.strip()

def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")

def build_info(root):
    """Preserve archive provenance; never borrow an enclosing checkout's identity."""
    path = root / "BUILD_INFO"
    if (root / ".git").exists():
        info = {
            "git_sha": output(["git", "rev-parse", "HEAD"], cwd=root),
            "git_dirty": str(bool(output(["git", "status", "--porcelain"], cwd=root))).lower(),
            "commit_date": output(["git", "show", "-s", "--format=%cs", "HEAD"], cwd=root),
        }
    else:
        info = dict(line.split("=", 1) for line in path.read_text().splitlines() if "=" in line)
    if (not re.fullmatch(r"[0-9a-f]{12,40}", info.get("git_sha", ""))
            or info.get("git_dirty") not in ("true", "false")
            or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", info.get("commit_date", ""))):
        raise ValueError("BUILD_INFO must contain valid git_sha, git_dirty and commit_date values")
    if info["git_dirty"] == "true":
        where = ("the checkout contains uncommitted changes or untracked files (see git status)"
                 if (root / ".git").exists() else "BUILD_INFO says the source has uncommitted changes")
        raise Refused(4, "ASSET_SOURCE_MISMATCH",
                      f"{where}. The installer rejects daemon assets built from this source. "
                      "Build from a clean checkout of the commit.")
    # Rewriting also invalidates transport's build identity for dirty-only changes.
    path.write_text("".join(f"{key}={info[key]}\n" for key in ("git_sha", "git_dirty", "commit_date")))
    return info

def build_image(stage, work, info, target):
    log = ROOT / "target/artifact-build.log"
    log.parent.mkdir(parents=True, exist_ok=True)
    print(f"Building the daemon in release mode with cargo. Full output goes to {log}", flush=True)
    # Cargo's messages (JSON) and its progress lines both go to the log. A successful build
    # prints nothing more; a failed one prints its errors and names the log.
    args = ["cargo", "build", "--locked", "--release", "--target", target, "-p", "engine",
            "--message-format=json"]
    for binary in BINARIES:
        args += ["--bin", binary]
    with log.open("w") as stream:
        failed = subprocess.run([str(arg) for arg in args], cwd=ROOT, stdout=stream,
                                stderr=subprocess.STDOUT).returncode
    lines = log.read_text().splitlines()
    artifacts = [json.loads(line) for line in lines if line.startswith("{")]
    if failed:
        for item in artifacts:
            if item.get("reason") == "compiler-message" and item["message"]["level"] == "error":
                print(item["message"]["rendered"], file=sys.stderr)
        for line in [line for line in lines if not line.startswith("{")][-20:]:
            print(line, file=sys.stderr)
        raise ValueError(f"cargo build failed with exit code {failed}. See {log} for the full output.")
    print(next((line.strip() for line in reversed(lines) if line.strip().startswith("Finished")),
               "cargo build finished"), flush=True)
    libraries = {}
    # Cargo states where every library it compiled lives; nothing here is spelled by hand.
    # Both directories are needed: the cross-compiled rlibs and the host proc-macros.
    search = set()
    executables = {}
    for item in artifacts:
        if item.get("reason") != "compiler-artifact":
            continue
        name = item["target"]["name"]
        if item.get("executable"):
            executables[name] = Path(item["executable"])
        for filename in item["filenames"]:
            if Path(filename).suffix in (".rlib", ".rmeta", ".dylib", ".so"):
                search.add(Path(filename).parent)
            if filename.endswith(".rlib") and f"/{target}/" in filename:
                libraries[name] = Path(filename)
    (stage / "bin").mkdir()
    for binary in BINARIES:
        shutil.copy2(executables[binary], stage / "bin" / binary)

    # Link a build-time projection to the exact image libraries, without a new crate.
    helper = work / "artifact-self"
    args = ["rustc", "--edition=2024", "--target", target, ROOT / "scripts/artifact-self.rs",
            "-o", helper]
    for alias, name in (("circular_core", "circular_core"), ("circular_transport", "transport"),
                        ("serde_json", "serde_json")):
        args += ["--extern", f"{alias}={libraries[name]}"]
    # The cross-compiled directory answers first; the host one only carries proc-macros.
    for directory in sorted(search, key=lambda path: (f"/{target}/" not in str(path), str(path))):
        args += ["-L", f"dependency={directory}"]
    run(args)
    description = json.loads(output([helper]))
    identity = description["identity"]
    expected = {"git_sha": info["git_sha"][:12], "git_dirty": info["git_dirty"] == "true",
                "commit_date": info["commit_date"], "target": target}
    if any(identity[key] != value for key, value in expected.items()):
        raise ValueError("The compiled BuildIdentity does not match BUILD_INFO.")
    # Read the linked image's deployment requirement, never the host OS version.
    minimums = []
    for binary in BINARIES:
        load_commands = output(["otool", "-l", stage / "bin" / binary])
        versions = re.findall(r"\bminos\s+(\d+(?:\.\d+)+)", load_commands)
        if not versions:
            versions = re.findall(r"cmd LC_VERSION_MIN_MACOSX\s+cmdsize \d+\s+version (\d+(?:\.\d+)+)", load_commands)
        if not versions:
            raise ValueError(f"cannot read minimum macOS version from {binary}")
        minimums.extend(versions)
    identity["minimum_os_version"] = max(minimums, key=lambda v: tuple(map(int, v.split("."))))
    return description

def build_bundle(root, stage):
    docs = stage / "docs"
    docs.mkdir()
    pages = []
    # One enumeration produces both projections; retain all Markdown, including Retired.
    for source in sorted((root / "reference").rglob("*.md")):
        key = source.relative_to(root / "reference").as_posix()
        destination = docs / "pages" / key
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
        pages.append(f"pages/{key}")
    if not pages:
        raise ValueError("No Markdown pages found in reference.")
    write_json(docs / "index.json", pages)

def stage_notices(root, stage):
    for name in ("NOTICE", "LICENSE", "vendor/cel/LICENSE"):
        destination = stage / name
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / name, destination)

def validate_asset(asset, description, pages):
    """No publication with a missing or partial component."""
    for name in BINARIES:
        path = asset / "bin" / name
        if not path.is_file() or not os.access(path, os.X_OK):
            raise ValueError(f"missing executable: bin/{name}")
    docs = asset / "docs"
    actual = json.loads((docs / "index.json").read_text())
    if not pages or actual != pages or len(set(actual)) != len(actual):
        raise ValueError("The bundle index does not match the generated page list.")
    if sorted(p.relative_to(docs).as_posix() for p in (docs / "pages").rglob("*.md")) != sorted(pages):
        raise ValueError("The bundled Markdown files do not match the index.")
    if json.loads((asset / "self.json").read_text()) != description:
        raise ValueError("self.json does not match the compatibility information from the build.")
    if "identity" not in description or len(description) < 2:
        raise ValueError("self.json is missing the build identity or compatibility information.")
    # The installer copies these files into another tree; a link would point outside it.
    for path in asset.rglob("*"):
        if path.is_symlink():
            raise ValueError(f"link in the asset: {path.relative_to(asset)}")

def smoke(asset, description):
    version = output([asset / "bin/circular-daemon", "--version"], timeout=30)
    identity = description["identity"]
    expected = (f"circular-daemon {identity['version']} ({identity['git_sha']}"
                f"{'-dirty' if identity['git_dirty'] else ''} {identity['commit_date']} {identity['target']})")
    if version.splitlines()[0] != expected:
        raise ValueError("The daemon's --version output does not match the build identity in self.json.")
    print(version, flush=True)

def anonymous(member):
    """The archive names no account of the machine that built it."""
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    return member

def pack(asset, archive):
    with tarfile.open(archive, "w:gz") as stream:
        stream.add(asset, arcname=asset.name, filter=anonymous)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    checksum = archive.with_name(archive.name + ".sha256")
    checksum.write_text(f"{digest}  {archive.name}\n")
    return checksum

def build_asset():
    # First: a tree the installer would refuse is refused before anything is built.
    info = build_info(ROOT)
    target = next(line[len("host: "):] for line in output(["rustc", "-vV"]).splitlines()
                  if line.startswith("host: "))
    name = asset_name(target)
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    archive = dist / f"{name}.tar.gz"
    for existing in (archive, archive.with_name(archive.name + ".sha256")):
        if existing.exists():
            raise Refused(5, "LOCATION_OCCUPIED",
                          f"{existing} already exists. Remove it or use a fresh checkout.")
    with tempfile.TemporaryDirectory(prefix=".asset-", dir=dist) as temporary:
        work = Path(temporary)
        stage = work / name
        stage.mkdir()
        description = build_image(stage, work, info, target)
        build_bundle(ROOT, stage)
        stage_notices(ROOT, stage)
        write_json(stage / "self.json", description)
        pages = json.loads((stage / "docs/index.json").read_text())
        validate_asset(stage, description, pages)
        smoke(stage, description)
        partial = work / archive.name
        checksum = pack(stage, partial)
        partial.rename(archive)
        checksum.rename(dist / checksum.name)
    print(f"Asset: {archive}", flush=True)
    print(f"SHA-256: {dist / checksum.name}", flush=True)
    return archive

if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__,
                            formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
    try:
        build_asset()
    except Refused as refused:
        print(f"build-artifact: {refused.reason}: {refused}", file=sys.stderr)
        sys.exit(refused.code)
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        print(f"build-artifact: BUILD_FAILED: {error}", file=sys.stderr)
        sys.exit(6)
