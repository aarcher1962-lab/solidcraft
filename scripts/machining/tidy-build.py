#!/usr/bin/env python3
"""Removes the copies of crates in target/debug that today's checks no longer use (they reached
44 GB once). Never `cargo clean`: that would build about 1,300 crates again.

  tidy-build.py        says what would go
  tidy-build.py --go   removes it

Cargo itself names the files in use, through `check.sh used`; if that fails, nothing is removed.
Anything touched in the last two hours stays. Run it with no other build going.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
DEBUG = os.path.join(os.path.dirname(os.path.dirname(HERE)), "target", "debug")
HASH = re.compile(r"-([0-9a-f]{16})(?=[./]|$)")
RECENT = 2 * 3600


def hash_of(name):
    found = HASH.findall(name)
    return found[-1] if found else None


def size(path):
    if not os.path.isdir(path) or os.path.islink(path):
        return os.lstat(path).st_blocks * 512
    return sum(os.lstat(os.path.join(r, f)).st_blocks * 512 for r, _, fs in os.walk(path) for f in fs)


def in_use():
    """The hashes in the names of the files in use, and those files' inodes (a program's final
    copy has no hash, but is the same file as one that has)."""
    with tempfile.TemporaryDirectory() as logs:
        done = subprocess.run([os.path.join(HERE, "check.sh"), "used"], env=dict(os.environ, MACHINING_LOGS=logs))
        if done.returncode:
            sys.exit("cargo could not list the files in use: nothing removed")
        with open(os.path.join(logs, "used.log")) as f:
            messages = [json.loads(line) for line in f if line.startswith("{")]
    hashes, inodes, finished = set(), set(), 0
    for m in messages:
        finished += m.get("reason") == "build-finished" and bool(m.get("success"))
        for path in [*m.get("filenames", []), m.get("out_dir"), m.get("executable")]:
            if path:
                hashes.update(HASH.findall(path))
                if os.path.exists(path):
                    inodes.add(os.stat(path).st_ino)
    if finished != 5:
        sys.exit("cargo's list of the files in use is not whole: nothing removed")
    return hashes, inodes


def main():
    go = sys.argv[1:] == ["--go"]
    if sys.argv[1:] and not go:
        sys.exit(__doc__)
    if not os.path.isdir(DEBUG):
        sys.exit("there is no target/debug to tidy")
    keep, inodes = in_use()
    since = time.time() - RECENT
    deps = list(os.scandir(os.path.join(DEBUG, "deps")))
    for e in deps:
        s = e.stat(follow_symlinks=False)
        if (s.st_ino in inodes or s.st_mtime > since) and hash_of(e.name):
            keep.add(hash_of(e.name))
    old = [e.path for e in deps + list(os.scandir(os.path.join(DEBUG, "build"))) if hash_of(e.name) and hash_of(e.name) not in keep]
    # The checks build without it, so all of it is left over from other commands.
    incremental = os.path.join(DEBUG, "incremental")
    if os.path.isdir(incremental):
        old.append(incremental)
    print(f"{len(old)} old files and folders, {sum(map(size, old)) / 1e9:.1f} GB" + ("" if go else "; --go removes them"))
    if go:
        for path in old:
            if os.path.isdir(path):
                shutil.rmtree(path)
            else:
                os.unlink(path)
        print(f"removed; {shutil.disk_usage(DEBUG).free / 1e9:.0f} GB free")


if __name__ == "__main__":
    main()
